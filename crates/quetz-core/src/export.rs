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
    pub seed: u64,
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
    /// Altura MIDI en la que el sample suena sin transponer; solo con `sample`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<i32>,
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
        seed: score.seed,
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
                    Timbre::Sample { path, .. } => Some(path),
                    Timbre::Wave { .. } => None,
                },
                root: match &i.timbre {
                    Timbre::Sample { root, .. } => Some(*root),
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

    /// Compara con `tests/snapshots/<nombre>.json`, incrustado al compilar para que la prueba
    /// también corra en un binario cruzado (Linux, WASM). Con `QUETZ_UPDATE=1` reescribe el
    /// archivo; el cambio se revisa en el diff de git antes del commit.
    fn snapshot(name: &str, expected: &str, src: &str, seed: u64) {
        let toml = include_str!("../../../examples/quetz.toml");
        let (m, s) = crate::compile("quetz.toml", toml, name, src, seed).unwrap();
        let actual = serde_json::to_string_pretty(&export(&m, &s)).unwrap() + "\n";
        if std::env::var_os("QUETZ_UPDATE").is_some() {
            let path = format!("{}/tests/snapshots/{name}.json", env!("CARGO_MANIFEST_DIR"));
            std::fs::write(&path, &actual).unwrap();
            return;
        }
        assert_eq!(
            expected.replace("\r\n", "\n"),
            actual,
            "la partitura de {name} cambió"
        );
    }

    #[test]
    fn partitura_de_patrones() {
        snapshot(
            "patrones",
            include_str!("../tests/snapshots/patrones.json"),
            include_str!("../../../examples/patrones.qtz"),
            0,
        );
    }

    /// Cubre `sin`, `rand` y `floor` dentro del evaluador: si una plataforma redondea distinto, falla aquí.
    #[test]
    fn partitura_de_lenguaje_con_semilla() {
        snapshot(
            "lenguaje",
            include_str!("../tests/snapshots/lenguaje.json"),
            include_str!("../../../examples/lenguaje.qtz"),
            7,
        );
    }
}
