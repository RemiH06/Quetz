//! `quetz.toml`: instrumentos con color único y timbre (fórmula o sample).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use toml::Spanned;

use crate::diag::{Diagnostic, Span};
use crate::eval::note_midi;
use crate::math::{self, TAU};
use crate::parser::parse_expr;

/// Muestras de un periodo de `wave`.
pub const TABLE_SIZE: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Env {
    pub a: f64,
    pub d: f64,
    pub s: f64,
    pub r: f64,
}

/// Sin `env`, un ataque y una salida cortos para que la nota no truene.
pub const DEFAULT_ENV: Env = Env {
    a: 5.0,
    d: 0.0,
    s: 1.0,
    r: 50.0,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Timbre {
    /// Fórmula y un periodo muestreado en `TABLE_SIZE` puntos de `x ∈ [0, tau)`.
    Wave { formula: String, table: Vec<f64> },
    /// Ruta relativa a `quetz.toml`. `data` se llena al compilar, solo si el instrumento suena.
    Sample {
        path: String,
        path_span: Span,
        /// Altura MIDI en la que el sample suena tal cual se grabó (`root`, `do4` por omisión).
        root: i32,
        data: Option<SampleData>,
    },
}

/// Un sample decodificado: mono, en [-1, 1], a su frecuencia de muestreo original.
#[derive(Clone, Debug, PartialEq)]
pub struct SampleData {
    pub rate: u32,
    pub frames: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Instrument {
    pub name: String,
    pub color: String,
    pub timbre: Timbre,
    pub env: Env,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub name: Option<String>,
    pub bpm: Option<f64>,
    pub instruments: BTreeMap<String, Instrument>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawManifest {
    project: Option<RawProject>,
    #[serde(default)]
    instruments: BTreeMap<String, Spanned<RawInstrument>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProject {
    name: Option<String>,
    bpm: Option<Spanned<f64>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInstrument {
    color: Spanned<String>,
    wave: Option<Spanned<String>>,
    sample: Option<Spanned<String>>,
    root: Option<Spanned<String>>,
    env: Option<Spanned<Env>>,
}

fn span_of<T>(s: &Spanned<T>) -> Span {
    Span::new(s.span().start, s.span().end)
}

pub fn parse(file: &str, src: &str) -> Result<Manifest, Diagnostic> {
    let err = |span: Span, msg: String| Diagnostic::new(file, src, span, msg);
    let raw: RawManifest = toml::from_str(src).map_err(|e| {
        let span = e
            .span()
            .map_or(Span::new(0, 0), |r| Span::new(r.start, r.end));
        err(span, format!("manifiesto inválido: {}", e.message()))
    })?;

    let (name, bpm) = match raw.project {
        Some(p) => {
            if let Some(b) = &p.bpm
                && !(b.get_ref().is_finite() && *b.get_ref() > 0.0)
            {
                return Err(err(
                    span_of(b),
                    "`bpm` debe ser un número mayor que 0".into(),
                ));
            }
            (p.name, p.bpm.map(Spanned::into_inner))
        }
        None => (None, None),
    };

    let mut instruments = BTreeMap::new();
    let mut colors: BTreeMap<String, String> = BTreeMap::new();
    for (inst_name, spanned) in raw.instruments {
        let whole = span_of(&spanned);
        let raw = spanned.into_inner();
        if !is_ident(&inst_name) {
            return Err(err(
                whole,
                format!(
                    "`{inst_name}` no sirve como nombre de instrumento: usa letras, dígitos y `_`, sin empezar con dígito"
                ),
            ));
        }

        let color = raw.color.get_ref();
        let color_span = span_of(&raw.color);
        let hex = color
            .strip_prefix('#')
            .filter(|h| h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()));
        if hex.is_none() {
            return Err(err(
                color_span,
                format!("el color de `{inst_name}` debe ser hexadecimal como \"#E4572E\""),
            ));
        }
        let key = color.to_ascii_uppercase();
        if let Some(other) = colors.get(&key) {
            return Err(err(
                color_span,
                format!(
                    "`{inst_name}` y `{other}` tienen el mismo color {key}: cada instrumento necesita uno propio"
                ),
            ));
        }
        colors.insert(key.clone(), inst_name.clone());

        if let (Some(r), None) = (&raw.root, &raw.sample) {
            return Err(err(
                span_of(r),
                format!("`root` solo va con `sample`, y `{inst_name}` no tiene"),
            ));
        }
        let timbre = match (raw.wave, raw.sample) {
            (Some(w), None) => {
                // shortcut: asume una cadena básica sin escapes (comillas + 1); basta para fórmulas.
                let inner = span_of(&w).start + 1;
                let at = |s: Span| Span::new(inner + s.start, inner + s.end);
                let formula = w.into_inner();
                let expr = parse_expr(file, &formula).map_err(|d| err(at(d.span), d.message))?;
                let mut table = Vec::with_capacity(TABLE_SIZE);
                for i in 0..TABLE_SIZE {
                    let x = TAU * i as f64 / TABLE_SIZE as f64;
                    let y = math::eval(&expr, &|n| (n == "x").then_some(x))
                        .map_err(|(m, s)| err(at(s), m))?;
                    if !y.is_finite() {
                        return Err(err(
                            at(expr.span()),
                            format!(
                                "la fórmula de `{inst_name}` no da un número finito en x = {x:.4}"
                            ),
                        ));
                    }
                    table.push(y);
                }
                Timbre::Wave { formula, table }
            }
            (None, Some(s)) => {
                let root = match &raw.root {
                    None => 60,
                    Some(r) => note_midi(r.get_ref()).ok_or_else(|| {
                        err(
                            span_of(r),
                            format!("`root` es una nota como \"do4\", no \"{}\"", r.get_ref()),
                        )
                    })?,
                };
                Timbre::Sample {
                    path_span: span_of(&s),
                    path: s.into_inner(),
                    root,
                    data: None,
                }
            }
            (Some(_), Some(_)) => {
                return Err(err(
                    whole,
                    format!("`{inst_name}` tiene `wave` y `sample`: elige uno"),
                ));
            }
            (None, None) => {
                return Err(err(
                    whole,
                    format!("`{inst_name}` necesita `wave` o `sample`"),
                ));
            }
        };

        let env = match raw.env {
            Some(e) => {
                let v = *e.get_ref();
                let ok = [v.a, v.d, v.r].iter().all(|t| t.is_finite() && *t >= 0.0)
                    && (0.0..=1.0).contains(&v.s);
                if !ok {
                    return Err(err(
                        span_of(&e),
                        "en `env`, `a`, `d` y `r` son ms mayores o iguales a 0 y `s` va de 0 a 1"
                            .into(),
                    ));
                }
                v
            }
            None => DEFAULT_ENV,
        };

        instruments.insert(
            inst_name.clone(),
            Instrument {
                name: inst_name,
                color: key,
                timbre,
                env,
            },
        );
    }
    Ok(Manifest {
        name,
        bpm,
        instruments,
    })
}

#[derive(Deserialize)]
struct LooseManifest {
    #[serde(default)]
    instruments: BTreeMap<String, LooseInstrument>,
}

#[derive(Deserialize)]
struct LooseInstrument {
    color: Option<Spanned<String>>,
}

/// Color de cada instrumento y dónde está escrito (sin comillas), para el editor. A diferencia
/// de `parse`, solo exige TOML válido: con un color repetido o una fórmula rota los colores
/// siguen ahí, que es justo cuando hacen falta. Ignora los colores que no son `#RRGGBB`.
pub fn colors(src: &str) -> Vec<(String, String, Span)> {
    let Ok(raw) = toml::from_str::<LooseManifest>(src) else {
        return Vec::new();
    };
    raw.instruments
        .into_iter()
        .filter_map(|(name, inst)| {
            let c = inst.color?;
            let hex = c.get_ref();
            let valid = hex.len() == 7
                && hex.starts_with('#')
                && hex[1..].chars().all(|c| c.is_ascii_hexdigit());
            // El rango de toml incluye las comillas.
            let s = span_of(&c);
            valid.then(|| {
                (
                    name,
                    hex.to_ascii_uppercase(),
                    Span::new(s.start + 1, s.end - 1),
                )
            })
        })
        .collect()
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifiesto_de_ejemplo() {
        let m = parse("quetz.toml", include_str!("../../../examples/quetz.toml")).unwrap();
        assert_eq!(m.bpm, Some(120.0));
        assert_eq!(m.instruments.len(), 4);
        assert!(matches!(
            m.instruments["metal_drum"].timbre,
            Timbre::Sample { .. }
        ));
        let Timbre::Wave { table, .. } = &m.instruments["guitar"].timbre else {
            panic!()
        };
        assert_eq!(table.len(), TABLE_SIZE);
    }

    #[test]
    fn colores_para_el_editor() {
        // Color repetido y fórmula rota: `parse` falla, `colors` no.
        let src = "[instruments.a]\ncolor = \"#e4572e\"\nwave = \"sin(\"\n[instruments.b]\ncolor = '#E4572E'\n[instruments.c]\ncolor = \"rojo\"";
        assert!(parse("q", src).is_err());
        let c = colors(src);
        let got: Vec<_> = c
            .iter()
            .map(|(n, hex, s)| (n.as_str(), hex.as_str(), &src[s.start..s.end]))
            .collect();
        assert_eq!(
            got,
            vec![("a", "#E4572E", "#e4572e"), ("b", "#E4572E", "#E4572E")]
        );
        assert!(colors("[instruments.a\n").is_empty());
    }

    #[test]
    fn color_repetido_nombra_a_ambos() {
        let src = "[instruments.a]\ncolor = \"#ff0000\"\nwave = \"sin(x)\"\n[instruments.b]\ncolor = \"#FF0000\"\nwave = \"sin(x)\"\n";
        let e = parse("quetz.toml", src).unwrap_err();
        assert!(e.message.contains("`b` y `a`"), "{}", e.message);
        assert_eq!(e.line, 5);
    }

    #[test]
    fn wave_y_sample_excluyentes() {
        let ambos = "[instruments.a]\ncolor = \"#ff0000\"\nwave = \"sin(x)\"\nsample = \"k.wav\"\n";
        assert!(parse("q", ambos).unwrap_err().message.contains("elige uno"));
        let ninguno = "[instruments.a]\ncolor = \"#ff0000\"\n";
        assert!(
            parse("q", ninguno)
                .unwrap_err()
                .message
                .contains("necesita")
        );
    }

    #[test]
    fn error_en_formula_apunta_dentro_del_toml() {
        let src = "[instruments.a]\ncolor = \"#ff0000\"\nwave = \"sin(x) + foo(x)\"\n";
        let e = parse("quetz.toml", src).unwrap_err();
        assert_eq!((e.line, e.col), (3, 18));
    }

    #[test]
    fn error_de_sintaxis_en_formula() {
        let src = "[instruments.a]\ncolor = \"#ff0000\"\nwave = \"sin(x\"\n";
        let e = parse("quetz.toml", src).unwrap_err();
        assert_eq!((e.line, e.col), (3, 14));
    }

    #[test]
    fn raiz_de_sample() {
        let src = "[instruments.k]\ncolor = \"#ff0000\"\nsample = \"k.wav\"\nroot = \"do2\"\n";
        let m = parse("q", src).unwrap();
        assert!(matches!(
            m.instruments["k"].timbre,
            Timbre::Sample { root: 36, .. }
        ));
        let mala = src.replace("do2", "zz");
        assert!(parse("q", &mala).unwrap_err().message.contains("`root`"));
        let sin_sample =
            "[instruments.a]\ncolor = \"#ff0000\"\nwave = \"sin(x)\"\nroot = \"do2\"\n";
        assert!(
            parse("q", sin_sample)
                .unwrap_err()
                .message
                .contains("solo va con `sample`")
        );
    }

    #[test]
    fn formula_no_finita() {
        let src = "[instruments.a]\ncolor = \"#ff0000\"\nwave = \"ln(x)\"\n";
        assert!(parse("q", src).unwrap_err().message.contains("finito"));
    }
}
