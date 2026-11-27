//! Núcleo de Quetz: fuente → partitura → muestras. Sin E/S de archivos ni de audio (RNF-05),
//! para que la CLI, QuetzBeats y WASM usen el mismo código.

pub mod diag;
pub mod eval;
pub mod export;
mod lexer;
pub mod manifest;
mod math;
pub mod parser;
pub mod synth;

pub use diag::Diagnostic;
pub use eval::{Event, Score};
pub use manifest::Manifest;

/// Pila que necesita `compile` en el peor caso (recursión hasta el tope de anidación, en debug).
/// En Windows el hilo principal tiene 1 MB: quien llama corre `compile` en un hilo con esta pila.
pub const STACK_BYTES: usize = 64 << 20;

/// Carga el manifiesto y evalúa un `.qtz` a partitura. `seed` es la semilla global de `rand`
/// y `noise`: la misma fuente con la misma semilla da la misma partitura.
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
    Ok((manifest, score))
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
