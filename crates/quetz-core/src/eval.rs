//! Evalúa un programa a partitura: una lista finita de eventos con tiempo absoluto.

use std::collections::BTreeMap;

use crate::diag::{Diagnostic, Span};
use crate::manifest::{Manifest, Timbre};
use crate::math;
use crate::parser::{Expr, Part, Program};

/// Profundidad máxima de partes anidadas; evita desbordar la pila con una parte que se toca a sí misma.
const MAX_DEPTH: usize = 256;
const DEFAULT_VEL: f64 = 0.8;

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub start_ms: f64,
    pub dur_ms: f64,
    pub midi: i32,
    pub vel: f64,
    pub instrument: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Score {
    /// Ordenados por inicio; a igual inicio, en orden de aparición.
    pub events: Vec<Event>,
    pub length_ms: f64,
}

/// Un patrón con tiempos relativos a su propio inicio.
#[derive(Default)]
struct Pattern {
    events: Vec<Event>,
    length: f64,
}

impl Pattern {
    fn push_at(&mut self, offset: f64, other: Pattern) {
        self.events.extend(other.events.into_iter().map(|e| Event {
            start_ms: e.start_ms + offset,
            ..e
        }));
        self.length = self.length.max(offset + other.length);
    }
}

/// Altura MIDI de un nombre de nota en solfeo de do fijo (`do4` = 60), o `None` si no es nota.
pub fn note_midi(name: &str) -> Option<i32> {
    let bases = [
        ("sol", 7),
        ("do", 0),
        ("re", 2),
        ("mi", 4),
        ("fa", 5),
        ("la", 9),
        ("si", 11),
    ];
    let (rest, base) = bases
        .iter()
        .find_map(|(b, v)| name.strip_prefix(b).map(|r| (r, *v)))?;
    let (rest, alter) = match rest.as_bytes().first() {
        Some(b'#') => (&rest[1..], 1),
        Some(b'b') => (&rest[1..], -1),
        _ => (rest, 0),
    };
    let octave = match rest {
        "" => 4,
        d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => i32::from(d.as_bytes()[0] - b'0'),
        _ => return None,
    };
    Some(12 * (octave + 1) + base + alter)
}

struct Eval<'a> {
    file: &'a str,
    src: &'a str,
    manifest: &'a Manifest,
    parts: BTreeMap<&'a str, Vec<&'a Part>>,
}

pub fn evaluate(
    file: &str,
    src: &str,
    program: &Program,
    manifest: &Manifest,
) -> Result<Score, Diagnostic> {
    let mut ev = Eval {
        file,
        src,
        manifest,
        parts: BTreeMap::new(),
    };
    for part in &program.parts {
        if note_midi(&part.name).is_some() || part.name == "_" {
            return Err(ev.err(
                part.name_span,
                format!(
                    "`{}` es una nota; elige otro nombre para la parte",
                    part.name
                ),
            ));
        }
        if let Some((inst, span)) = &part.instrument
            && !manifest.instruments.contains_key(inst)
        {
            return Err(ev.err(
                *span,
                format!("el instrumento `{inst}` no está en quetz.toml"),
            ));
        }
        let layers = ev.parts.entry(part.name.as_str()).or_default();
        if layers
            .iter()
            .any(|p| p.instrument.as_ref().map(|i| &i.0) == part.instrument.as_ref().map(|i| &i.0))
        {
            return Err(ev.err(
                part.name_span,
                format!("ya hay una parte `{}` con ese mismo instrumento", part.name),
            ));
        }
        layers.push(part);
    }

    let mut song = Pattern::default();
    for play in &program.plays {
        let p = ev.pattern(play, None, 0)?;
        song.push_at(song.length, p);
    }
    song.events
        .sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms));
    Ok(Score {
        events: song.events,
        length_ms: song.length,
    })
}

impl Eval<'_> {
    fn err(&self, span: Span, msg: String) -> Diagnostic {
        Diagnostic::new(self.file, self.src, span, msg)
    }

    fn number(&self, e: &Expr) -> Result<f64, Diagnostic> {
        math::eval(e, &|_| None).map_err(|(m, s)| self.err(s, m))
    }

    fn pattern(&self, e: &Expr, inst: Option<&str>, depth: usize) -> Result<Pattern, Diagnostic> {
        if depth > MAX_DEPTH {
            return Err(self.err(
                e.span(),
                format!("más de {MAX_DEPTH} partes anidadas: ¿una parte se toca a sí misma?"),
            ));
        }
        match e {
            Expr::Ident { name, span } => {
                let Some(layers) = self.parts.get(name.as_str()) else {
                    if note_midi(name).is_some() || name == "_" {
                        return Err(self.err(
                            *span,
                            format!("`{name}` necesita una duración, como `{name}(500)`"),
                        ));
                    }
                    return Err(self.err(*span, format!("no hay ninguna parte llamada `{name}`")));
                };
                let mut out = Pattern::default();
                for layer in layers {
                    let layer_inst = layer.instrument.as_ref().map(|i| i.0.as_str()).or(inst);
                    if layer_inst.is_none() {
                        return Err(self.err(*span, format!("la parte `{name}` no tiene instrumento: agrega `@instrumento` antes de `part {name}`")));
                    }
                    let mut seq = Pattern::default();
                    for stmt in &layer.body {
                        let p = self.pattern(stmt, layer_inst, depth + 1)?;
                        seq.push_at(seq.length, p);
                    }
                    out.push_at(0.0, seq);
                }
                Ok(out)
            }
            Expr::Call {
                name,
                name_span,
                args,
                span,
            } => {
                let midi = note_midi(name);
                if midi.is_none() && name != "_" {
                    return Err(self.err(
                        *name_span,
                        format!("`{name}` no es una nota ni un silencio"),
                    ));
                }
                let mut dur = None;
                let mut vel = DEFAULT_VEL;
                for arg in args {
                    match &arg.name {
                        None if dur.is_none() => {
                            dur = Some((self.number(&arg.value)?, arg.value.span()))
                        }
                        None => return Err(self.err(
                            arg.value.span(),
                            "sobra este argumento: una nota recibe su duración y, opcional, `vel:`"
                                .into(),
                        )),
                        Some((n, s)) if n == "vel" => {
                            if midi.is_none() {
                                return Err(self.err(*s, "un silencio no lleva `vel`".into()));
                            }
                            vel = self.number(&arg.value)?;
                            if !(0.0..=1.0).contains(&vel) {
                                return Err(self.err(
                                    arg.value.span(),
                                    format!("`vel` va de 0 a 1, no {vel}"),
                                ));
                            }
                        }
                        Some((n, s)) => {
                            return Err(self.err(*s, format!("argumento desconocido `{n}`")));
                        }
                    }
                }
                let Some((dur, dur_span)) = dur else {
                    return Err(self.err(*span, format!("falta la duración: `{name}(500)`")));
                };
                if !(dur.is_finite() && dur >= 0.0) {
                    return Err(self.err(
                        dur_span,
                        format!("la duración debe ser un número de ms mayor o igual a 0, no {dur}"),
                    ));
                }
                let Some(midi) = midi else {
                    return Ok(Pattern {
                        events: Vec::new(),
                        length: dur,
                    });
                };
                let Some(inst) = inst else {
                    return Err(self.err(*span, "esta nota no tiene instrumento: ponla dentro de una parte con `@instrumento`".into()));
                };
                // shortcut: los samples se tocan desde la iteración 4 (RF-15); por ahora se rechazan aquí.
                if matches!(
                    self.manifest.instruments[inst].timbre,
                    Timbre::Sample { .. }
                ) {
                    return Err(self.err(
                        *span,
                        format!("`{inst}` usa un sample y todavía no se pueden tocar samples"),
                    ));
                }
                let event = Event {
                    start_ms: 0.0,
                    dur_ms: dur,
                    midi,
                    vel,
                    instrument: inst.to_string(),
                };
                Ok(Pattern {
                    events: vec![event],
                    length: dur,
                })
            }
            other => Err(self.err(
                other.span(),
                "aquí va una nota, un silencio o una parte".into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest;
    use crate::parser::parse_program;

    const TOML: &str = "[instruments.guitar]\ncolor = \"#E4572E\"\nwave = \"sin(x)\"\n[instruments.piano]\ncolor = \"#F3C969\"\nwave = \"sin(x)\"\n[instruments.kick]\ncolor = \"#2E86AB\"\nsample = \"k.wav\"\n";

    fn run(src: &str) -> Result<Score, Diagnostic> {
        let m = manifest::parse("quetz.toml", TOML).unwrap();
        evaluate("t.qtz", src, &parse_program("t.qtz", src)?, &m)
    }

    #[test]
    fn alturas() {
        assert_eq!(note_midi("do4"), Some(60));
        assert_eq!(note_midi("do"), Some(60));
        assert_eq!(note_midi("do#5"), Some(73));
        assert_eq!(note_midi("sib3"), Some(58));
        assert_eq!(note_midi("la4"), Some(69));
        assert_eq!(note_midi("sol#"), Some(68));
        assert_eq!(note_midi("sola"), None);
        assert_eq!(note_midi("do10"), None);
        assert_eq!(note_midi("riff"), None);
    }

    #[test]
    fn secuencia_con_silencios() {
        let s =
            run("@guitar part m { do4(1000) _(1500) re4(500, vel: 0.5) mi4(1s) }\nplay m").unwrap();
        let starts: Vec<_> = s.events.iter().map(|e| (e.start_ms, e.midi)).collect();
        assert_eq!(starts, vec![(0.0, 60), (2500.0, 62), (3000.0, 64)]);
        assert_eq!(s.events[1].vel, 0.5);
        assert_eq!(s.length_ms, 4000.0);
    }

    #[test]
    fn capas_y_varios_play() {
        let s =
            run("@guitar part r { do(1000) }\n@piano part r { mi(500) mi(2000) }\nplay r\nplay r")
                .unwrap();
        assert_eq!(s.events.len(), 6);
        assert_eq!(s.length_ms, 5000.0);
        assert_eq!(s.events[3].start_ms, 2500.0);
    }

    #[test]
    fn herencia_de_instrumento() {
        let s = run("part motivo { do(100) }\n@piano part r { motivo motivo }\nplay r").unwrap();
        assert!(s.events.iter().all(|e| e.instrument == "piano"));
    }

    #[test]
    fn parte_sin_instrumento_es_error() {
        let e = run("part subida { do(200) }\nplay subida").unwrap_err();
        assert!(e.message.contains("no tiene instrumento"));
        assert_eq!(e.line, 2);
    }

    #[test]
    fn errores_de_uso() {
        assert!(
            run("@guitar part r { do }\nplay r")
                .unwrap_err()
                .message
                .contains("duración")
        );
        assert!(
            run("@guitar part r { do(1) }\n@guitar part r { re(1) }")
                .unwrap_err()
                .message
                .contains("mismo instrumento")
        );
        assert!(
            run("@violin part r { do(1) }")
                .unwrap_err()
                .message
                .contains("no está en quetz.toml")
        );
        assert!(
            run("@guitar part r { do(1, vel: 2) }\nplay r")
                .unwrap_err()
                .message
                .contains("de 0 a 1")
        );
        assert!(
            run("@kick part r { do(1) }\nplay r")
                .unwrap_err()
                .message
                .contains("sample")
        );
        assert!(
            run("@guitar part r { r }\nplay r")
                .unwrap_err()
                .message
                .contains("anidadas")
        );
        assert!(
            run("play nada")
                .unwrap_err()
                .message
                .contains("ninguna parte")
        );
    }

    #[test]
    fn sin_play_no_suena() {
        assert!(run("@guitar part r { do(1) }").unwrap().events.is_empty());
    }
}
