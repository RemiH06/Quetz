//! `quetz lsp`: servidor de Language Server Protocol por stdin/stdout.
//!
//! Da tres cosas: el error de `quetz check` en vivo, el color de cada instrumento con su selector
//! en `quetz.toml`, y la notificación propia `quetz/decorations` con los rangos que el editor
//! pinta (`editors/vscode/extension.js`). JSON-RPC a mano con `serde_json`: son siete mensajes y
//! no justifican `lsp-server` ni `tower-lsp`.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use serde_json::{Value, json};

use quetz_core::diag::Span;
use quetz_core::{manifest, marks};

/// Fondos de referencia: Dark Modern y Light Modern de VS Code.
const DARK_BG: [u8; 3] = [0x1F, 0x1F, 0x1F];
const LIGHT_BG: [u8; 3] = [0xFF, 0xFF, 0xFF];
/// WCAG AA para texto normal: el decorador es texto.
const MIN_CONTRAST: f64 = 4.5;

pub fn run() -> Result<(), String> {
    // Un hilo lee y otro trabaja: así se juntan las teclas que llegan mientras se compila y
    // solo se compila la última versión.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        while let Ok(Some(msg)) = read_message(&mut input) {
            if tx.send(msg).is_err() {
                break;
            }
        }
    });
    let mut server = Server::default();
    while let Ok(first) = rx.recv() {
        let mut dirty = BTreeSet::new();
        for msg in std::iter::once(first).chain(rx.try_iter()) {
            match server.handle(&msg, &mut dirty) {
                Flow::Continue => {}
                Flow::Exit => return Ok(()),
            }
        }
        if !dirty.is_empty() {
            server.refresh(&dirty);
        }
    }
    Ok(())
}

fn read_message(input: &mut impl BufRead) -> std::io::Result<Option<Value>> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            length = v.trim().parse::<usize>().ok();
        }
    }
    let Some(length) = length else {
        return Ok(None);
    };
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    Ok(serde_json::from_slice(&body).ok())
}

fn send(msg: &Value) {
    let body = msg.to_string();
    let mut out = std::io::stdout().lock();
    // Si el editor cerró la tubería no hay a quién avisarle.
    let _ = write!(out, "Content-Length: {}\r\n\r\n{body}", body.len());
    let _ = out.flush();
}

fn notify(method: &str, params: Value) {
    send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
}

enum Flow {
    Continue,
    Exit,
}

struct Doc {
    path: PathBuf,
    text: String,
}

#[derive(Default)]
struct Server {
    /// Documentos abiertos, por URI tal como la mandó el editor.
    docs: BTreeMap<String, Doc>,
    /// Error de cada `.qtz` abierto: (URI del archivo donde está, diagnóstico LSP).
    errors: BTreeMap<String, Option<(String, Value)>>,
    /// URIs con diagnósticos publicados, para limpiarlos cuando se arreglan.
    published: BTreeSet<String>,
}

impl Server {
    fn handle(&mut self, msg: &Value, dirty: &mut BTreeSet<String>) -> Flow {
        let method = msg["method"].as_str().unwrap_or("");
        let params = &msg["params"];
        let uri = params["textDocument"]["uri"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let result = match method {
            "initialize" => Some(json!({
                "capabilities": {
                    "textDocumentSync": { "openClose": true, "change": 1 },
                    "colorProvider": true,
                },
                "serverInfo": { "name": "quetz", "version": env!("CARGO_PKG_VERSION") },
            })),
            "shutdown" => Some(Value::Null),
            "exit" => return Flow::Exit,
            "textDocument/didOpen" => {
                let text = params["textDocument"]["text"].as_str().unwrap_or("");
                if let Some(path) = uri_to_path(&uri) {
                    let text = text.to_string();
                    self.docs.insert(uri.clone(), Doc { path, text });
                    dirty.insert(uri);
                }
                None
            }
            "textDocument/didChange" => {
                // Sincronización completa: el último cambio trae el texto entero.
                let changes = params["contentChanges"].as_array();
                let text = changes
                    .and_then(|c| c.last())
                    .and_then(|c| c["text"].as_str());
                if let (Some(doc), Some(text)) = (self.docs.get_mut(&uri), text) {
                    doc.text = text.to_string();
                    dirty.insert(uri);
                }
                None
            }
            "textDocument/didClose" => {
                self.docs.remove(&uri);
                self.errors.remove(&uri);
                dirty.insert(uri);
                None
            }
            "textDocument/documentColor" => Some(self.document_colors(&uri)),
            "textDocument/colorPresentation" => {
                let c = &params["color"];
                let byte =
                    |k: &str| (c[k].as_f64().unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round() as u8;
                let hex = to_hex([byte("red"), byte("green"), byte("blue")]);
                Some(json!([{ "label": hex }]))
            }
            _ => {
                if msg.get("id").is_some() {
                    let error = json!({ "code": -32601, "message": format!("`{method}` no está implementado") });
                    send(&json!({ "jsonrpc": "2.0", "id": msg["id"], "error": error }));
                }
                None
            }
        };
        if let Some(result) = result {
            send(&json!({ "jsonrpc": "2.0", "id": msg["id"], "result": result }));
        }
        Flow::Continue
    }

    /// Texto de un archivo: el del editor si está abierto (aunque no esté guardado), si no el del disco.
    fn text_of(&self, path: &Path) -> Option<String> {
        match self.docs.values().find(|d| d.path == path) {
            Some(d) => Some(d.text.clone()),
            None => std::fs::read_to_string(path).ok(),
        }
    }

    fn uri_of(&self, path: &Path) -> String {
        self.docs
            .iter()
            .find(|(_, d)| d.path == path)
            .map_or_else(|| path_to_uri(path), |(u, _)| u.clone())
    }

    /// Recompila lo que cambió. Si cambió un `quetz.toml`, todos los `.qtz`: puede cambiar
    /// colores y errores de cualquiera.
    fn refresh(&mut self, dirty: &BTreeSet<String>) {
        let toml_changed = dirty.iter().any(|u| u.ends_with("quetz.toml"));
        let qtz: Vec<String> = self
            .docs
            .keys()
            .filter(|u| u.ends_with(".qtz") && (toml_changed || dirty.contains(*u)))
            .cloned()
            .collect();
        for uri in qtz {
            let error = self.check(&uri);
            self.errors.insert(uri.clone(), error);
            self.decorate(&uri);
        }
        self.publish();
    }

    fn check(&self, uri: &str) -> Option<(String, Value)> {
        let doc = &self.docs[uri];
        let Some(manifest_path) = crate::find_manifest(&doc.path) else {
            let msg = "no encontré quetz.toml en esta carpeta ni en las superiores";
            return Some((uri.to_string(), diagnostic(&doc.text, Span::new(0, 0), msg)));
        };
        let root = manifest_path.parent()?.to_path_buf();
        let manifest_src = self.text_of(&manifest_path).unwrap_or_default();
        let main = crate::relative(&root, &doc.path)?;
        let read = |rel: &str| {
            let path = root.join(rel);
            match self.docs.values().find(|d| d.path == path) {
                Some(d) => Ok(d.text.clone().into_bytes()),
                None => std::fs::read(&path).map_err(|e| e.to_string()),
            }
        };
        let project = quetz_core::Project {
            manifest_src: &manifest_src,
            main: &main,
            seed: 0,
            display_prefix: "",
            read: &read,
        };
        let d = quetz_core::compile_project(&project).err()?;
        // Sin prefijo, `d.file` es relativo a la raíz del proyecto.
        let path = root.join(&d.file);
        let text = self.text_of(&path).unwrap_or_default();
        Some((self.uri_of(&path), diagnostic(&text, d.span, &d.message)))
    }

    fn publish(&mut self) {
        let mut by_uri: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for (uri, d) in self.errors.values().flatten() {
            let list = by_uri.entry(uri.clone()).or_default();
            if !list.contains(d) {
                list.push(d.clone());
            }
        }
        for uri in self.published.iter().filter(|u| !by_uri.contains_key(*u)) {
            notify(
                "textDocument/publishDiagnostics",
                json!({ "uri": uri, "diagnostics": [] }),
            );
        }
        for (uri, list) in &by_uri {
            notify(
                "textDocument/publishDiagnostics",
                json!({ "uri": uri, "diagnostics": list }),
            );
        }
        self.published = by_uri.into_keys().collect();
    }

    fn decorate(&self, uri: &str) {
        let doc = &self.docs[uri];
        let colors: BTreeMap<String, String> = crate::find_manifest(&doc.path)
            .and_then(|m| self.text_of(&m))
            .map(|src| {
                manifest::colors(&src)
                    .into_iter()
                    .map(|(n, c, _)| (n, c))
                    .collect()
            })
            .unwrap_or_default();
        let mut groups: BTreeMap<&str, (Vec<Value>, Vec<Value>)> = BTreeMap::new();
        for m in marks::instrument_marks(&doc.text) {
            let Some(color) = colors.get(&m.instrument) else {
                continue;
            };
            let (names, parts) = groups.entry(color).or_default();
            names.push(range(&doc.text, m.name));
            parts.extend(m.part.map(|p| range(&doc.text, p)));
        }
        let groups: Vec<Value> = groups
            .into_iter()
            .map(|(color, (names, parts))| {
                let rgb = parse_hex(color).unwrap_or(DARK_BG);
                json!({
                    "dark": to_hex(readable(rgb, DARK_BG)),
                    "light": to_hex(readable(rgb, LIGHT_BG)),
                    "names": names,
                    "parts": parts,
                })
            })
            .collect();
        notify("quetz/decorations", json!({ "uri": uri, "groups": groups }));
    }

    fn document_colors(&self, uri: &str) -> Value {
        let Some(path) = uri_to_path(uri) else {
            return json!([]);
        };
        if path.file_name().is_none_or(|n| n != "quetz.toml") {
            return json!([]);
        }
        let src = self.text_of(&path).unwrap_or_default();
        let list: Vec<Value> = manifest::colors(&src)
            .into_iter()
            .filter_map(|(_, hex, span)| {
                let [r, g, b] = parse_hex(&hex)?;
                let f = |v: u8| f64::from(v) / 255.0;
                Some(json!({
                    "range": range(&src, span),
                    "color": { "red": f(r), "green": f(g), "blue": f(b), "alpha": 1.0 },
                }))
            })
            .collect();
        json!(list)
    }
}

fn diagnostic(src: &str, span: Span, message: &str) -> Value {
    json!({ "range": range(src, span), "severity": 1, "source": "quetz", "message": message })
}

fn range(src: &str, span: Span) -> Value {
    json!({ "start": position(src, span.start), "end": position(src, span.end.max(span.start)) })
}

/// Posición LSP: línea desde 0 y columna en unidades UTF-16, como las cuenta VS Code.
fn position(src: &str, byte: usize) -> Value {
    let mut byte = byte.min(src.len());
    while !src.is_char_boundary(byte) {
        byte -= 1;
    }
    let line_start = src[..byte].rfind('\n').map_or(0, |i| i + 1);
    json!({
        "line": src[..byte].matches('\n').count(),
        "character": src[line_start..byte].encode_utf16().count(),
    })
}

/// `file:///c%3A/Users/...` → `c:/Users/...`. Solo `file:`; lo demás no está en disco.
fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(v) = rest
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    let path = String::from_utf8(out).ok()?;
    // En Windows la ruta llega como `/c:/...`.
    let windows = path.len() >= 3 && path.as_bytes()[0] == b'/' && path.as_bytes()[2] == b':';
    // `absolute` deja la ruta igual que las de `find_manifest`, para poder compararlas.
    std::path::absolute(if windows { &path[1..] } else { &path[..] }).ok()
}

/// Inversa de `uri_to_path`, con la forma que usa VS Code: unidad en minúscula y `:` escapado.
fn path_to_uri(path: &Path) -> String {
    let mut p = path.to_string_lossy().replace('\\', "/");
    if p.as_bytes().get(1) == Some(&b':') {
        p = format!("/{}{}", p[..1].to_ascii_lowercase(), &p[1..]);
    }
    let mut uri = String::from("file://");
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            uri.push(b as char);
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

fn parse_hex(hex: &str) -> Option<[u8; 3]> {
    let h = hex.strip_prefix('#')?;
    let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok();
    (h.len() == 6).then_some([byte(0)?, byte(2)?, byte(4)?])
}

fn to_hex([r, g, b]: [u8; 3]) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

fn luminance(rgb: [u8; 3]) -> f64 {
    let lin = |v: u8| {
        let c = f64::from(v) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// El color del instrumento ajustado para que se lea sobre `bg` (WCAG AA). Solo mueve la
/// luminosidad en HSL: el matiz es la identidad del instrumento y no se toca.
fn readable(rgb: [u8; 3], bg: [u8; 3]) -> [u8; 3] {
    let (h, s, mut l) = to_hsl(rgb);
    let step = if luminance(bg) < 0.5 { 0.01 } else { -0.01 };
    let mut c = rgb;
    while contrast(c, bg) < MIN_CONTRAST && (0.0..=1.0).contains(&(l + step)) {
        l += step;
        c = from_hsl(h, s, l);
    }
    c
}

fn to_hsl([r, g, b]: [u8; 3]) -> (f64, f64, f64) {
    let [r, g, b] = [r, g, b].map(|v| f64::from(v) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> [u8; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r, g, b].map(|v| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colores_legibles_sin_cambiar_matiz() {
        let toml = include_str!("../../../examples/quetz.toml");
        for (name, hex, _) in manifest::colors(toml) {
            let rgb = parse_hex(&hex).unwrap();
            for bg in [DARK_BG, LIGHT_BG] {
                let c = readable(rgb, bg);
                assert!(
                    contrast(c, bg) >= MIN_CONTRAST,
                    "{name} {hex} sobre {bg:?}: {}",
                    to_hex(c)
                );
                assert!(
                    (to_hsl(c).0 - to_hsl(rgb).0).abs() < 4.0,
                    "{name}: cambió el matiz"
                );
                assert!(
                    c != [0; 3] && c != [255; 3],
                    "{name}: llegó a negro o blanco puro"
                );
            }
        }
        // Un color que ya se lee no se toca.
        assert_eq!(readable([0xF3, 0xC9, 0x69], DARK_BG), [0xF3, 0xC9, 0x69]);
    }

    #[test]
    fn rutas_y_uris_de_vscode() {
        let uri = "file:///c%3A/Users/hecto/Mi%20Carpeta/demo.qtz";
        let path = uri_to_path(uri).unwrap();
        assert_eq!(path, PathBuf::from("c:/Users/hecto/Mi Carpeta/demo.qtz"));
        assert_eq!(path_to_uri(&path), uri);
        assert_eq!(
            path_to_uri(Path::new("C:\\a\\b.qtz")),
            "file:///c%3A/a/b.qtz"
        );
        if cfg!(unix) {
            assert_eq!(
                uri_to_path("file:///home/r/a.qtz").unwrap(),
                PathBuf::from("/home/r/a.qtz")
            );
        }
        assert!(uri_to_path("untitled:Untitled-1").is_none());
    }

    #[test]
    fn posiciones_en_utf16() {
        let src = "ñ😀a\nb";
        assert_eq!(position(src, 6), json!({ "line": 0, "character": 3 }));
        assert_eq!(position(src, 8), json!({ "line": 1, "character": 0 }));
        // A media letra o fuera del texto, se ajusta en vez de entrar en pánico.
        assert_eq!(position(src, 1), json!({ "line": 0, "character": 0 }));
        assert_eq!(position(src, 99), json!({ "line": 1, "character": 1 }));
    }

    #[test]
    fn mensajes_con_encabezado() {
        let raw = b"Content-Length: 17\r\n\r\n{\"method\":\"exit\"}";
        let msg = read_message(&mut &raw[..]).unwrap().unwrap();
        assert_eq!(msg["method"], "exit");
        assert!(read_message(&mut &b""[..]).unwrap().is_none());
    }
}
