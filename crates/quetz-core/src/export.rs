//! La partitura como dato: el contrato con QuetzBeats (RF-13). Cambiar un campo es cambiar `VERSION`.

use serde::Serialize;

use crate::eval::Score;
use crate::manifest::{Env, Manifest, Timbre};

pub const VERSION: u32 = 0;

#[derive(Serialize)]
pub struct Export<'a> {
    pub version: u32,
    pub name: Option<&'a str>,
    pub bpm: Option<f64>,
    pub length_ms: f64,
    /// Todos los del manifiesto, en orden alfabético, aunque no suenen: el editor necesita sus colores.
    pub instruments: Vec<ExportInstrument<'a>>,
    pub events: Vec<ExportEvent<'a>>,
}

#[derive(Serialize)]
pub struct ExportInstrument<'a> {
    pub name: &'a str,
    pub color: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wave: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample: Option<&'a str>,
    pub env: Env,
}

#[derive(Serialize)]
pub struct ExportEvent<'a> {
    pub start_ms: f64,
    pub dur_ms: f64,
    pub midi: i32,
    pub vel: f64,
    pub instrument: &'a str,
    pub color: &'a str,
}

pub fn export<'a>(manifest: &'a Manifest, score: &'a Score) -> Export<'a> {
    Export {
        version: VERSION,
        name: manifest.name.as_deref(),
        bpm: manifest.bpm,
        length_ms: score.length_ms,
        instruments: manifest
            .instruments
            .values()
            .map(|i| ExportInstrument {
                name: &i.name,
                color: &i.color,
                wave: match &i.timbre {
                    Timbre::Wave { formula, .. } => Some(formula),
                    Timbre::Sample { .. } => None,
                },
                sample: match &i.timbre {
                    Timbre::Sample { path } => Some(path),
                    Timbre::Wave { .. } => None,
                },
                env: i.env,
            })
            .collect(),
        events: score
            .events
            .iter()
            .map(|e| ExportEvent {
                start_ms: e.start_ms,
                dur_ms: e.dur_ms,
                midi: e.midi,
                vel: e.vel,
                instrument: &e.instrument,
                color: &manifest.instruments[&e.instrument].color,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Compara con `tests/snapshots/<nombre>.json`. Con `QUETZ_UPDATE=1` reescribe el archivo;
    /// el cambio se revisa en el diff de git antes del commit.
    fn snapshot(name: &str, actual: &str) {
        let path = format!("{}/tests/snapshots/{name}.json", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("QUETZ_UPDATE").is_some() {
            std::fs::create_dir_all(std::path::Path::new(&path).parent().unwrap()).unwrap();
            std::fs::write(&path, actual).unwrap();
            return;
        }
        let expected = std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("falta {path}; córrelo una vez con QUETZ_UPDATE=1"));
        assert_eq!(
            expected.replace("\r\n", "\n"),
            actual,
            "la partitura de {name} cambió"
        );
    }

    #[test]
    fn partitura_de_patrones() {
        let toml = include_str!("../../../examples/quetz.toml");
        let src = include_str!("../../../examples/patrones.qtz");
        let (m, s) = crate::compile("quetz.toml", toml, "patrones.qtz", src).unwrap();
        let json = serde_json::to_string_pretty(&export(&m, &s)).unwrap() + "\n";
        snapshot("patrones", &json);
    }
}
