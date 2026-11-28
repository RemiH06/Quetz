//! Núcleo de Quetz: fuente → partitura → muestras. Sin E/S de archivos ni de audio (RNF-05),
//! para que la CLI, QuetzBeats y WASM usen el mismo código.

pub mod diag;
pub mod eval;
pub mod export;
mod lexer;
pub mod manifest;
pub mod marks;
mod math;
pub mod parser;
pub mod synth;

pub use diag::Diagnostic;
pub use eval::{Event, Score};
pub use manifest::Manifest;

/// Pila que necesita `compile` en el peor caso (recursión hasta el tope de anidación, en debug).
/// En Windows el hilo principal tiene 1 MB: quien llama corre `compile` en un hilo con esta pila.
pub const STACK_BYTES: usize = 64 << 20;

/// Un proyecto: `quetz.toml`, su archivo principal y cómo leer los demás. Todas las rutas son
/// relativas a la carpeta de `quetz.toml` y usan `/`.
pub struct Project<'a> {
    pub manifest_src: &'a str,
    /// Archivo principal, como `"demo.qtz"`.
    pub main: &'a str,
    /// Semilla global de `rand` y `noise`.
    pub seed: u64,
    /// Se antepone a las rutas en los mensajes de error (por ejemplo `"examples/"`).
    pub display_prefix: &'a str,
    /// Lee un archivo del proyecto. La CLI lee del disco; QuetzBeats, de memoria.
    pub read: &'a dyn Fn(&str) -> Result<Vec<u8>, String>,
}

/// Carga el manifiesto, el archivo principal y sus `import`, evalúa a partitura y carga los
/// samples de los instrumentos que suenan. La misma fuente con la misma semilla da la misma partitura.
pub fn compile_project(p: &Project) -> Result<(Manifest, Score), Diagnostic> {
    let manifest_name = format!("{}quetz.toml", p.display_prefix);
    let mut manifest = manifest::parse(&manifest_name, p.manifest_src)?;
    let mut loader = Loader {
        project: p,
        sources: Vec::new(),
        ids: std::collections::BTreeMap::new(),
        stack: Vec::new(),
    };
    loader.load(p.main, None)?;
    let sources: Vec<eval::Source> = loader
        .sources
        .into_iter()
        .map(|s| s.expect("cada módulo se termina de cargar"))
        .collect();
    let score = eval::evaluate_modules(&sources, &manifest, p.seed)?;

    let used: std::collections::BTreeSet<&str> =
        score.events.iter().map(|e| e.instrument.as_str()).collect();
    for inst in manifest.instruments.values_mut() {
        if let manifest::Timbre::Sample {
            path,
            path_span,
            data,
            ..
        } = &mut inst.timbre
            && used.contains(inst.name.as_str())
        {
            let fail =
                |msg: String| Diagnostic::new(&manifest_name, p.manifest_src, *path_span, msg);
            let bytes = (p.read)(path)
                .map_err(|e| fail(format!("no pude leer el sample de `{}`: {e}", inst.name)))?;
            *data = Some(synth::decode_wav(&bytes).map_err(|e| fail(format!("{path}: {e}")))?);
        }
    }
    Ok((manifest, score))
}

/// Evalúa un solo `.qtz`, sin `import` ni samples. Útil para pruebas y ejemplos cortos.
pub fn compile(
    manifest_file: &str,
    manifest_src: &str,
    file: &str,
    src: &str,
    seed: u64,
) -> Result<(Manifest, Score), Diagnostic> {
    let manifest = manifest::parse(manifest_file, manifest_src)?;
    let program = parser::parse_program(file, src)?;
    let score = eval::evaluate(file, src, &program, &manifest, seed)?;
    // Sin lector no hay samples, y `render` los necesita: mejor un error aquí que un pánico allá.
    for e in &score.events {
        if let manifest::Timbre::Sample { path_span, .. } =
            &manifest.instruments[&e.instrument].timbre
        {
            let msg = format!(
                "`{}` usa un sample y `compile` no lee archivos; usa `compile_project`",
                e.instrument
            );
            return Err(Diagnostic::new(
                manifest_file,
                manifest_src,
                *path_span,
                msg,
            ));
        }
    }
    Ok((manifest, score))
}

/// Carga módulos en profundidad, cada uno una sola vez, y detecta `import` circulares.
struct Loader<'p, 'a> {
    project: &'p Project<'a>,
    /// Índice = número de archivo; `None` mientras el módulo se está cargando.
    sources: Vec<Option<eval::Source>>,
    ids: std::collections::BTreeMap<String, usize>,
    /// Rutas en carga, para describir un ciclo.
    stack: Vec<String>,
}

/// Quién pidió un módulo: su nombre visible, su texto y dónde está el `import`.
type Importer<'s> = (&'s str, &'s str, diag::Span);

impl Loader<'_, '_> {
    fn load(&mut self, path: &str, importer: Option<Importer>) -> Result<usize, Diagnostic> {
        let display = format!("{}{path}", self.project.display_prefix);
        let fail = |msg: String| match importer {
            Some((file, src, span)) => Diagnostic::new(file, src, span, msg),
            None => Diagnostic::new(&display, "", diag::Span::new(0, 0), msg),
        };
        if let Some(&id) = self.ids.get(path) {
            if self.stack.iter().any(|p| p == path) {
                let cycle = self.stack.join(" → ");
                return Err(fail(format!("`import` circular: {cycle} → {path}")));
            }
            return Ok(id);
        }
        let bytes =
            (self.project.read)(path).map_err(|e| fail(format!("no pude leer {display}: {e}")))?;
        let src =
            String::from_utf8(bytes).map_err(|_| fail(format!("{display} no está en UTF-8")))?;
        let id = self.sources.len();
        self.sources.push(None);
        self.ids.insert(path.to_string(), id);
        let program = parser::parse_module(&display, &src, id)?;

        self.stack.push(path.to_string());
        let dir = path.rfind('/').map_or("", |i| &path[..=i]);
        let mut imports = std::collections::BTreeMap::new();
        for import in &program.imports {
            let child = format!("{dir}{}.qtz", import.module);
            let k = self.load(&child, Some((&display, &src, import.span)))?;
            if imports.insert(import.alias.clone(), k).is_some() {
                let msg = format!("el alias `{}` ya se usó en otro `import`", import.alias);
                return Err(Diagnostic::new(&display, &src, import.span, msg));
            }
        }
        self.stack.pop();
        self.sources[id] = Some(eval::Source {
            file: display,
            src,
            program,
            imports,
        });
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use sha2::{Digest, Sha256};

    const TOML: &str = include_str!("../../../examples/quetz.toml");
    const MELODIA: &str = include_str!("../../../examples/melodia.qtz");

    fn sha(pcm: &[i16]) -> String {
        let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// RNF-01: este hash debe salir igual en Windows, Linux y WASM. Si cambia a propósito
    /// (otro timbre, otra envolvente), se actualiza aquí y se vuelve a verificar en las tres.
    #[test]
    fn melodia_determinista() {
        let (m, s) = super::compile("quetz.toml", TOML, "melodia.qtz", MELODIA, 0).unwrap();
        let a = super::synth::render(&s, &m);
        assert_eq!(a, super::synth::render(&s, &m));
        assert_eq!(
            sha(&a),
            "a0aef1f2b5669e132a466a5bf3255fa7dc322a42f08312ef5e3046e14cbc5863"
        );
    }

    /// Compila un proyecto en memoria: `files` son (ruta, contenido) relativos a `quetz.toml`.
    fn project(
        files: &[(&str, &[u8])],
        main: &str,
    ) -> Result<(super::Manifest, super::Score), super::Diagnostic> {
        let files: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|(p, b)| (p.to_string(), b.to_vec()))
            .collect();
        let read = move |path: &str| {
            files
                .iter()
                .find(|(p, _)| p == path)
                .map(|(_, b)| b.clone())
                .ok_or_else(|| "no existe".to_string())
        };
        let p = super::Project {
            manifest_src: TOML,
            main,
            seed: 0,
            display_prefix: "",
            read: &read,
        };
        super::compile_project(&p)
    }

    const DEMO: &[(&str, &[u8])] = &[
        ("demo.qtz", include_bytes!("../../../examples/demo.qtz")),
        (
            "samples.qtz",
            include_bytes!("../../../examples/samples.qtz"),
        ),
        (
            "samples/kick.wav",
            include_bytes!("../../../examples/samples/kick.wav"),
        ),
    ];

    /// RF-11: `part riff = samp.riff@bass` con `@metal_drum` toma los tiempos y alturas del bajo
    /// de samples.qtz con el timbre del bombo. Y el demo completo suena igual en toda plataforma.
    #[test]
    fn demo_completo() {
        let (m, s) = project(DEMO, "demo.qtz").unwrap();
        let drum: Vec<_> = s
            .events
            .iter()
            .filter(|e| e.instrument == "metal_drum")
            .take(4)
            .map(|e| (e.start_ms, e.midi))
            .collect();
        assert_eq!(
            drum,
            vec![(0.0, 36), (500.0, 36), (625.0, 31), (1000.0, 36)]
        );
        assert!(
            !s.events.iter().any(|e| e.instrument == "bass"),
            "samples.qtz no toca nada por su cuenta"
        );
        let pcm = super::synth::render(&s, &m);
        assert_eq!(
            sha(&pcm),
            "2850f85ec2b13b1114ddcd90d48721f9347ccd6b030478b12fb738d3f9c8c567"
        );
    }

    #[test]
    fn compile_sin_lector_rechaza_samples() {
        let e = super::compile(
            "quetz.toml",
            TOML,
            "t.qtz",
            "@metal_drum part p { do(1) }\nplay p",
            0,
        )
        .unwrap_err();
        assert!(e.message.contains("compile_project"), "{}", e.message);
    }

    #[test]
    fn errores_de_modulos() {
        let circular: &[(&str, &[u8])] = &[
            ("a.qtz", b"import b\n@guitar part p { b.q }\nplay p"),
            ("b.qtz", b"import a\npart q { do(1) }"),
        ];
        let e = project(circular, "a.qtz").unwrap_err();
        assert!(
            e.message.contains("circular: a.qtz → b.qtz → a.qtz"),
            "{}",
            e.message
        );
        assert_eq!(e.file, "b.qtz");

        let falta: &[(&str, &[u8])] = &[("a.qtz", b"import nada\nplay x")];
        let e = project(falta, "a.qtz").unwrap_err();
        assert!(e.message.contains("no pude leer nada.qtz"), "{}", e.message);
        assert_eq!((e.file.as_str(), e.line), ("a.qtz", 1));

        // Un error dentro del módulo cita el módulo, no a quien lo importa. Y el import se
        // resuelve en la carpeta del que importa: desde lib/a.qtz, `b` es lib/b.qtz.
        let dentro: &[(&str, &[u8])] = &[
            ("lib/a.qtz", b"import b\n@guitar part p { b.q(1) }\nplay p"),
            ("lib/b.qtz", b"part q(n) {\n  do(n, vel: 9)\n}"),
        ];
        let e = project(dentro, "lib/a.qtz").unwrap_err();
        assert!(e.message.contains("de 0 a 1"), "{}", e.message);
        assert_eq!((e.file.as_str(), e.line), ("lib/b.qtz", 2));

        let miembro: &[(&str, &[u8])] = &[
            ("a.qtz", b"import b\n@guitar part p { b.nada }\nplay p"),
            ("b.qtz", b""),
        ];
        assert!(
            project(miembro, "a.qtz")
                .unwrap_err()
                .message
                .contains("no tiene una parte")
        );
    }

    #[test]
    fn miembros_de_modulo() {
        let files: &[(&str, &[u8])] = &[
            (
                "a.qtz",
                b"import teoria as t\n@guitar part p { t.acorde(re)(100) t.raiz(200) }\nplay p",
            ),
            (
                "teoria.qtz",
                b"val raiz = sol\nfn acorde(r) { return [r, r + 4, r + 7] }",
            ),
        ];
        let (_, s) = project(files, "a.qtz").unwrap();
        let t: Vec<_> = s.events.iter().map(|e| (e.start_ms, e.midi)).collect();
        assert_eq!(t, vec![(0.0, 62), (0.0, 66), (0.0, 69), (100.0, 67)]);
    }

    /// RF-15: el sample se transpone remuestreando; una octava arriba dura la mitad.
    #[test]
    fn sample_transpuesto() {
        let toml_wav = include_bytes!("../../../examples/samples/kick.wav");
        let sounding = |note: &str| {
            let src = format!("@metal_drum part p {{ {note}(1000) }}\nplay p");
            let files: &[(&str, &[u8])] =
                &[("p.qtz", src.as_bytes()), ("samples/kick.wav", toml_wav)];
            let (m, s) = project(files, "p.qtz").unwrap();
            let pcm = super::synth::render(&s, &m);
            pcm.iter().rposition(|x| *x != 0).unwrap() + 1
        };
        let (base, octava) = (sounding("la1"), sounding("la2"));
        assert!(
            (octava as f64 / base as f64 - 0.5).abs() < 0.01,
            "{base} contra {octava}"
        );
        let sin_wav: &[(&str, &[u8])] = &[("p.qtz", b"@metal_drum part p { do(1) }\nplay p")];
        assert!(
            project(sin_wav, "p.qtz")
                .unwrap_err()
                .message
                .contains("no pude leer el sample")
        );
    }

    /// RNF-04: ninguna entrada, por rota que esté, termina en pánico. Muta los ejemplos de forma
    /// determinista (borra, duplica o inserta fragmentos) y exige un `Ok` o un diagnóstico.
    #[test]
    fn entradas_rotas_no_entran_en_panico() {
        const PIECES: [&str; 16] = [
            "(", ")", "{", "}", "[", "]", "@", ".", ",", ">>", "&", "..", "-", "\"", "1/0", "do#9",
        ];
        let sources = [
            MELODIA,
            include_str!("../../../examples/patrones.qtz"),
            include_str!("../../../examples/demo.qtz"),
        ];
        // 400 rondas en cada `cargo test`; `QUETZ_FUZZ=20000 cargo test` para una corrida larga.
        let rounds: usize = std::env::var("QUETZ_FUZZ")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(400);
        let failures = std::thread::Builder::new()
            .stack_size(super::STACK_BYTES)
            .spawn(move || {
                let mut state = 0x5EED_u64;
                let mut next = |n: usize| {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    (state >> 33) as usize % n.max(1)
                };
                let mut failures = Vec::new();
                for round in 0..rounds {
                    let src = sources[round % sources.len()];
                    let mut s: Vec<char> = src.chars().collect();
                    for _ in 0..1 + next(3) {
                        let at = next(s.len());
                        match next(3) {
                            0 => {
                                let end = (at + next(8)).min(s.len());
                                s.drain(at..end);
                            }
                            1 => {
                                let end = (at + next(12)).min(s.len());
                                let chunk: Vec<char> = s[at..end].to_vec();
                                s.splice(at..at, chunk);
                            }
                            _ => {
                                let piece = PIECES[next(PIECES.len())];
                                s.splice(at..at, piece.chars());
                            }
                        }
                    }
                    let mutated: String = s.into_iter().collect();
                    let caught = std::panic::catch_unwind(|| {
                        // El render solo de partituras cortas: una de 1 h tarda y no prueba nada nuevo.
                        super::compile("quetz.toml", TOML, "f.qtz", &mutated, 0).map(|(m, sc)| {
                            (sc.length_ms < 30_000.0).then(|| super::synth::render(&sc, &m).len())
                        })
                    });
                    if caught.is_err() {
                        failures.push(mutated);
                    }
                }
                failures
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(failures.is_empty(), "pánico con:\n{}", failures[0]);
    }

    /// Reglas de determinismo de docs/stack.md: nada de la libm del sistema ni de HashMap.
    #[test]
    fn sin_matematicas_de_plataforma() {
        // Sin el punto, para que esta lista no se detecte a sí misma.
        let methods = [
            "sin()", "cos()", "tan()", "asin()", "acos()", "atan()", "atan2(", "sinh()", "cosh()",
            "tanh()", "exp()", "ln()", "log10()", "log(", "powf(", "powi(", "exp2()", "cbrt()",
            "hypot(", "mul_add(",
        ];
        let mut banned: Vec<String> = methods.iter().map(|m| format!(".{m}")).collect();
        banned.extend([concat!("Hash", "Map"), concat!("Hash", "Set")].map(String::from));
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let src = std::fs::read_to_string(&path).unwrap();
            for (n, line) in src.lines().enumerate() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                for b in &banned {
                    assert!(
                        !line.contains(b),
                        "{}:{}: `{b}` rompe el determinismo; usa libm",
                        path.display(),
                        n + 1
                    );
                }
            }
        }
    }
}
