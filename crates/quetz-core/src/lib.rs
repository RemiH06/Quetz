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

/// Carga el manifiesto y evalúa un `.qtz` a partitura.
pub fn compile(
    manifest_file: &str,
    manifest_src: &str,
    file: &str,
    src: &str,
) -> Result<(Manifest, Score), Diagnostic> {
    let manifest = manifest::parse(manifest_file, manifest_src)?;
    let program = parser::parse_program(file, src)?;
    let score = eval::evaluate(file, src, &program, &manifest)?;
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
        let (m, s) = super::compile("quetz.toml", TOML, "melodia.qtz", MELODIA).unwrap();
        let a = super::synth::render(&s, &m);
        assert_eq!(a, super::synth::render(&s, &m));
        assert_eq!(
            sha(&a),
            "a0aef1f2b5669e132a466a5bf3255fa7dc322a42f08312ef5e3046e14cbc5863"
        );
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
