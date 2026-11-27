//! Evalúa un programa a partitura: una lista finita de eventos con tiempo absoluto.

use std::collections::BTreeMap;

use crate::diag::{Diagnostic, Span};
use crate::manifest::{Manifest, Timbre};
use crate::math;
use crate::parser::{Arg, BinOp, Expr, Part, Program};

/// Profundidad máxima de partes anidadas; evita desbordar la pila con una parte que se toca a sí misma.
// shortcut: el tope cuida la pila de 1 MB del hilo principal en Windows (debug). Con la recursión
// de `fn` (iteración 3) hace falta un límite de pasos (RNF-02) o una pila explícita.
const MAX_DEPTH: usize = 64;
/// Tope de eventos; `repeat(1000000000)` debe fallar con un mensaje, no agotar la memoria.
const MAX_EVENTS: usize = 1_000_000;
const DEFAULT_VEL: f64 = 0.8;
/// Nombres con significado propio que no pueden usarse para partes ni parámetros.
const RESERVED: [&str; 7] = ["part", "play", "nota", "sing", "repeat", "every", "_"];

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
#[derive(Clone, Default)]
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

    fn map(mut self, f: impl Fn(&mut Event)) -> Pattern {
        self.events.iter_mut().for_each(f);
        self
    }
}

/// Argumentos posicionales con su posición, y `vel` si vino.
type EventArgs = (Vec<(f64, Span)>, Option<f64>);

enum Value {
    Num(f64),
    Pat(Pattern),
    /// `sing(espera, dur)` esperando su nota: `sing(500, 200).do`.
    Sing {
        wait: f64,
        dur: f64,
    },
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

/// Lo que cambia al bajar por el árbol: instrumento heredado, parámetros visibles y profundidad.
#[derive(Clone, Copy)]
struct Ctx<'c> {
    inst: Option<&'c str>,
    vars: &'c BTreeMap<String, f64>,
    depth: usize,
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
        ev.check_name(&part.name, part.name_span, "la parte")?;
        for (i, (p, span)) in part.params.iter().enumerate() {
            ev.check_name(p, *span, "el parámetro")?;
            if part.params[..i].iter().any(|(q, _)| q == p) {
                return Err(ev.err(*span, format!("el parámetro `{p}` está repetido")));
            }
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

    let vars = BTreeMap::new();
    let cx = Ctx {
        inst: None,
        vars: &vars,
        depth: 0,
    };
    let mut song = Pattern::default();
    for play in &program.plays {
        let p = ev.pattern(play, cx)?;
        song.push_at(song.length, p);
        ev.check_size(song.events.len(), play.span())?;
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

    fn check_name(&self, name: &str, span: Span, what: &str) -> Result<(), Diagnostic> {
        let reason = if note_midi(name).is_some() {
            "es una nota"
        } else if RESERVED.contains(&name) {
            "es una palabra reservada"
        } else if math::call(name, &[]).is_some() || math::constant(name).is_some() {
            "es una función o constante matemática"
        } else {
            return Ok(());
        };
        Err(self.err(
            span,
            format!("`{name}` {reason}; elige otro nombre para {what}"),
        ))
    }

    fn check_size(&self, events: usize, span: Span) -> Result<(), Diagnostic> {
        if events > MAX_EVENTS {
            return Err(self.err(span, format!("la partitura pasa de {MAX_EVENTS} eventos")));
        }
        Ok(())
    }

    fn pattern(&self, e: &Expr, cx: Ctx) -> Result<Pattern, Diagnostic> {
        match self.value(e, cx)? {
            Value::Pat(p) => Ok(p),
            Value::Num(_) => Err(self.err(
                e.span(),
                "aquí va un patrón (notas, silencios o partes), no un número".into(),
            )),
            Value::Sing { .. } => Err(self.err(
                e.span(),
                "a `sing(...)` le falta la nota: `sing(500).do`".into(),
            )),
        }
    }

    fn number(&self, e: &Expr, cx: Ctx) -> Result<f64, Diagnostic> {
        match self.value(e, cx)? {
            Value::Num(n) => Ok(n),
            _ => Err(self.err(e.span(), "aquí va un número".into())),
        }
    }

    fn sequence(&self, body: &[Expr], cx: Ctx) -> Result<Pattern, Diagnostic> {
        let mut seq = Pattern::default();
        for stmt in body {
            let p = self.pattern(stmt, cx)?;
            seq.push_at(seq.length, p);
            self.check_size(seq.events.len(), stmt.span())?;
        }
        Ok(seq)
    }

    fn repeat(&self, p: Pattern, n: f64, span: Span) -> Result<Pattern, Diagnostic> {
        if !(n >= 0.0 && libm::floor(n) == n) {
            return Err(self.err(
                span,
                format!("las repeticiones son un entero mayor o igual a 0, no {n}"),
            ));
        }
        self.check_size(p.events.len().saturating_mul(n as usize), span)?;
        let mut out = Pattern::default();
        for _ in 0..n as usize {
            out.push_at(out.length, p.clone());
        }
        Ok(out)
    }

    fn value(&self, e: &Expr, cx: Ctx) -> Result<Value, Diagnostic> {
        if cx.depth > MAX_DEPTH {
            return Err(self.err(
                e.span(),
                format!("más de {MAX_DEPTH} partes anidadas: ¿una parte se toca a sí misma?"),
            ));
        }
        match e {
            Expr::Num { value, unit, span } => {
                math::to_ms(*value, unit.as_deref(), self.manifest.bpm)
                    .map(Value::Num)
                    .map_err(|m| self.err(*span, m))
            }
            Expr::Ident { name, span } => {
                if let Some(v) = cx.vars.get(name) {
                    Ok(Value::Num(*v))
                } else if self.parts.contains_key(name.as_str()) {
                    self.play_part(name, *span, &[], None, cx).map(Value::Pat)
                } else if let Some(c) = math::constant(name) {
                    Ok(Value::Num(c))
                } else if note_midi(name).is_some() || name == "_" {
                    Err(self.err(
                        *span,
                        format!("`{name}` necesita una duración, como `{name}(500)`"),
                    ))
                } else {
                    Err(self.err(*span, format!("`{name}` no es una parte ni un parámetro")))
                }
            }
            Expr::Neg { expr, .. } => Ok(Value::Num(-self.number(expr, cx)?)),
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => {
                let (l, r) = (self.value(left, cx)?, self.value(right, cx)?);
                match (op, l, r) {
                    (BinOp::Seq, Value::Pat(mut a), Value::Pat(b)) => {
                        a.push_at(a.length, b);
                        self.check_size(a.events.len(), *span)?;
                        Ok(Value::Pat(a))
                    }
                    (BinOp::Par, Value::Pat(mut a), Value::Pat(b)) => {
                        a.push_at(0.0, b);
                        self.check_size(a.events.len(), *span)?;
                        Ok(Value::Pat(a))
                    }
                    (BinOp::Mul, Value::Pat(p), Value::Num(n))
                    | (BinOp::Mul, Value::Num(n), Value::Pat(p)) => {
                        self.repeat(p, n, *span).map(Value::Pat)
                    }
                    (op, Value::Num(a), Value::Num(b)) if math::arith(*op, a, b).is_some() => {
                        Ok(Value::Num(math::arith(*op, a, b).unwrap()))
                    }
                    (BinOp::Seq | BinOp::Par, ..) => {
                        Err(self.err(*span, "`>>` y `&` unen patrones".into()))
                    }
                    _ => Err(self.err(
                        *span,
                        "esta operación necesita dos números, o un patrón por un número".into(),
                    )),
                }
            }
            Expr::Call {
                name,
                name_span,
                args,
                span,
            } => self.call(name, *name_span, args, *span, cx),
            Expr::Chord { notes, args, span } => {
                let (pos, vel) = self.event_args(
                    args,
                    1,
                    "un acorde recibe su duración y, opcional, `vel:`",
                    *span,
                    cx,
                )?;
                let vel = vel.unwrap_or(DEFAULT_VEL);
                let dur = self.duration(pos[0])?;
                let mut out = Pattern {
                    events: Vec::new(),
                    length: dur,
                };
                for (n, s) in notes {
                    let midi = note_midi(n)
                        .ok_or_else(|| self.err(*s, format!("`{n}` no es una nota")))?;
                    out.events.push(self.note(midi, dur, vel, *span, cx)?);
                }
                Ok(Value::Pat(out))
            }
            Expr::Block {
                name,
                name_span,
                args,
                body,
                span,
            } => {
                let nums: Vec<(f64, Span)> = args
                    .iter()
                    .map(|a| match &a.name {
                        Some((_, s)) => {
                            Err(self.err(*s, format!("`{name}` no recibe argumentos con nombre")))
                        }
                        None => Ok((self.number(&a.value, cx)?, a.value.span())),
                    })
                    .collect::<Result<_, _>>()?;
                let body = self.sequence(body, cx)?;
                match (name.as_str(), nums.as_slice()) {
                    ("repeat", [(n, _)]) => self.repeat(body, *n, *span).map(Value::Pat),
                    ("every", [(period, ps), (total, ts)]) => {
                        if !(period.is_finite() && *period > 0.0) {
                            return Err(self.err(*ps, "el periodo de `every` debe ser mayor que 0".into()));
                        }
                        let total = self.duration((*total, *ts))?;
                        let cycles = libm::ceil(total / period) as usize;
                        self.check_size(body.events.len().saturating_mul(cycles), *span)?;
                        let mut out = Pattern::default();
                        for k in 0..cycles {
                            out.push_at(k as f64 * period, body.clone());
                        }
                        // El bloque ocupa exactamente `total`; lo que se pasa se encima con lo que sigue.
                        out.length = total;
                        Ok(Value::Pat(out))
                    }
                    ("repeat", _) => Err(self.err(*span, "uso: `repeat(veces) { ... }`".into())),
                    ("every", _) => Err(self.err(*span, "uso: `every(periodo, total) { ... }`".into())),
                    _ => Err(self.err(*name_span, format!("`{name}` no recibe un bloque `{{ }}`; los bloques son de `repeat` y `every`"))),
                }
            }
            Expr::Method {
                target,
                name,
                name_span,
                args,
                span,
            } => match (self.value(target, cx)?, args) {
                (Value::Sing { wait, dur }, None) => {
                    let midi = note_midi(name)
                        .ok_or_else(|| self.err(*name_span, format!("`{name}` no es una nota")))?;
                    let ev = self.note(midi, dur, DEFAULT_VEL, *span, cx)?;
                    let ev = Event {
                        start_ms: wait,
                        ..ev
                    };
                    Ok(Value::Pat(Pattern {
                        events: vec![ev],
                        length: wait + dur,
                    }))
                }
                (Value::Pat(p), Some(args)) => {
                    let [Arg { name: None, value }] = args.as_slice() else {
                        return Err(self.err(*span, format!("`.{name}` recibe un número")));
                    };
                    let (x, xs) = (self.number(value, cx)?, value.span());
                    let p = match name.as_str() {
                        "up" if libm::floor(x) == x => p.map(|e| e.midi += x as i32),
                        "up" => return Err(self.err(xs, "`.up` transpone semitonos enteros".into())),
                        "speed" if x.is_finite() && x > 0.0 => Pattern {
                            length: p.length / x,
                            ..p.map(|e| {
                                e.start_ms /= x;
                                e.dur_ms /= x;
                            })
                        },
                        "speed" => return Err(self.err(xs, "`.speed` necesita un factor mayor que 0".into())),
                        "at" => {
                            let x = self.duration((x, xs))?;
                            let mut out = Pattern::default();
                            out.push_at(x, p);
                            out
                        }
                        "vel" if x.is_finite() && x >= 0.0 => p.map(|e| e.vel = libm::fmin(e.vel * x, 1.0)),
                        "vel" => return Err(self.err(xs, "`.vel` necesita un factor mayor o igual a 0".into())),
                        _ => return Err(self.err(*name_span, format!("los patrones no tienen `.{name}`: usa `.up`, `.speed`, `.at` o `.vel`"))),
                    };
                    Ok(Value::Pat(p))
                }
                (Value::Sing { .. }, Some(_)) => Err(self.err(
                    *name_span,
                    "después de `sing(...)` va una nota sin paréntesis: `sing(500).do`".into(),
                )),
                (Value::Pat(_), None) => Err(self.err(
                    *name_span,
                    format!("`.{name}` necesita paréntesis, como `.{name}(2)`"),
                )),
                (Value::Num(_), _) => {
                    Err(self.err(target.span(), "los números no tienen métodos".into()))
                }
            },
            Expr::Layer {
                target,
                instrument,
                instrument_span,
                ..
            } => {
                let (name, span, args): (&String, Span, &[Arg]) = match target.as_ref() {
                    Expr::Ident { name, span } => (name, *span, &[]),
                    Expr::Call {
                        name,
                        name_span,
                        args,
                        ..
                    } => (name, *name_span, args),
                    other => {
                        return Err(self.err(
                            other.span(),
                            "`@` elige la capa de una parte: `riff@piano`".into(),
                        ));
                    }
                };
                if !self.parts.contains_key(name.as_str()) {
                    return Err(self.err(span, format!("no hay ninguna parte llamada `{name}`")));
                }
                self.play_part(name, span, args, Some((instrument, *instrument_span)), cx)
                    .map(Value::Pat)
            }
        }
    }

    fn call(
        &self,
        name: &str,
        name_span: Span,
        args: &[Arg],
        span: Span,
        cx: Ctx,
    ) -> Result<Value, Diagnostic> {
        if name == "_" {
            let (pos, vel) =
                self.event_args(args, 1, "un silencio recibe solo su duración", span, cx)?;
            if vel.is_some() {
                return Err(self.err(span, "un silencio no lleva `vel`".into()));
            }
            let length = self.duration(pos[0])?;
            return Ok(Value::Pat(Pattern {
                events: Vec::new(),
                length,
            }));
        }
        if let Some(midi) = note_midi(name) {
            let (pos, vel) = self.event_args(
                args,
                1,
                "una nota recibe su duración y, opcional, `vel:`",
                span,
                cx,
            )?;
            let vel = vel.unwrap_or(DEFAULT_VEL);
            let dur = self.duration(pos[0])?;
            let ev = self.note(midi, dur, vel, span, cx)?;
            return Ok(Value::Pat(Pattern {
                events: vec![ev],
                length: dur,
            }));
        }
        match name {
            "nota" => {
                let (pos, vel) = self.event_args(
                    args,
                    2,
                    "uso: `nota(midi, duración)` y, opcional, `vel:`",
                    span,
                    cx,
                )?;
                let vel = vel.unwrap_or(DEFAULT_VEL);
                let (m, ms) = pos[0];
                if !(libm::floor(m) == m && (0.0..=127.0).contains(&m)) {
                    return Err(self.err(
                        ms,
                        format!("la altura MIDI es un entero de 0 a 127, no {m}"),
                    ));
                }
                let dur = self.duration(pos[1])?;
                let ev = self.note(m as i32, dur, vel, span, cx)?;
                Ok(Value::Pat(Pattern {
                    events: vec![ev],
                    length: dur,
                }))
            }
            "sing" => {
                let (pos, vel) = self.event_args(args, usize::MAX, "", span, cx)?;
                if vel.is_some() {
                    return Err(self.err(span, "`sing` no lleva `vel`".into()));
                }
                let (wait, dur) = match pos.as_slice() {
                    [d] => (0.0, self.duration(*d)?),
                    [w, d] => (self.duration(*w)?, self.duration(*d)?),
                    _ => {
                        return Err(self.err(
                            span,
                            "uso: `sing(duración).nota` o `sing(espera, duración).nota`".into(),
                        ));
                    }
                };
                Ok(Value::Sing { wait, dur })
            }
            _ if self.parts.contains_key(name) => self
                .play_part(name, name_span, args, None, cx)
                .map(Value::Pat),
            _ => {
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    if let Some((_, s)) = &a.name {
                        return Err(self.err(
                            *s,
                            "las funciones matemáticas no reciben argumentos con nombre".into(),
                        ));
                    }
                    values.push(self.number(&a.value, cx)?);
                }
                match math::call(name, &values) {
                    Some(r) => r.map(Value::Num).map_err(|m| self.err(span, m)),
                    None => Err(self.err(
                        name_span,
                        format!("`{name}` no es una nota, una parte ni una función"),
                    )),
                }
            }
        }
    }

    /// Argumentos posicionales numéricos (exactamente `n`, o los que haya si `n` es `usize::MAX`)
    /// y `vel:` opcional.
    fn event_args(
        &self,
        args: &[Arg],
        n: usize,
        usage: &str,
        span: Span,
        cx: Ctx,
    ) -> Result<EventArgs, Diagnostic> {
        let mut pos = Vec::new();
        let mut vel = None;
        for a in args {
            match &a.name {
                None => pos.push((self.number(&a.value, cx)?, a.value.span())),
                Some((k, _)) if k == "vel" => {
                    let v = self.number(&a.value, cx)?;
                    if !(0.0..=1.0).contains(&v) {
                        return Err(self.err(a.value.span(), format!("`vel` va de 0 a 1, no {v}")));
                    }
                    vel = Some(v);
                }
                Some((k, s)) => return Err(self.err(*s, format!("argumento desconocido `{k}`"))),
            }
        }
        if n != usize::MAX && pos.len() != n {
            return Err(self.err(span, usage.to_string()));
        }
        Ok((pos, vel))
    }

    fn duration(&self, (ms, span): (f64, Span)) -> Result<f64, Diagnostic> {
        if ms.is_finite() && ms >= 0.0 {
            Ok(ms)
        } else {
            Err(self.err(
                span,
                format!("la duración debe ser un número de ms mayor o igual a 0, no {ms}"),
            ))
        }
    }

    fn note(
        &self,
        midi: i32,
        dur: f64,
        vel: f64,
        span: Span,
        cx: Ctx,
    ) -> Result<Event, Diagnostic> {
        let Some(inst) = cx.inst else {
            return Err(self.err(
                span,
                "esta nota no tiene instrumento: ponla dentro de una parte con `@instrumento`"
                    .into(),
            ));
        };
        // shortcut: los samples se tocan desde la iteración 4 (RF-15); por ahora se rechazan aquí.
        if matches!(
            self.manifest.instruments[inst].timbre,
            Timbre::Sample { .. }
        ) {
            return Err(self.err(
                span,
                format!("`{inst}` usa un sample y todavía no se pueden tocar samples"),
            ));
        }
        Ok(Event {
            start_ms: 0.0,
            dur_ms: dur,
            midi,
            vel,
            instrument: inst.to_string(),
        })
    }

    /// Toca las capas de una parte (todas, o solo la de `only`) con sus argumentos.
    fn play_part(
        &self,
        name: &str,
        span: Span,
        args: &[Arg],
        only: Option<(&String, Span)>,
        cx: Ctx,
    ) -> Result<Pattern, Diagnostic> {
        let layers: Vec<&&Part> = self.parts[name]
            .iter()
            .filter(|l| {
                only.is_none_or(|(i, _)| l.instrument.as_ref().is_some_and(|(li, _)| li == i))
            })
            .collect();
        if let Some((inst, ispan)) = only
            && layers.is_empty()
        {
            return Err(self.err(ispan, format!("`{name}` no tiene una capa con `@{inst}`")));
        }
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            if let Some((_, s)) = &a.name {
                return Err(self.err(*s, "los argumentos de una parte van sin nombre".into()));
            }
            values.push(self.number(&a.value, cx)?);
        }
        let mut out = Pattern::default();
        for layer in layers {
            if layer.params.len() != values.len() {
                return Err(self.err(
                    span,
                    format!(
                        "`{name}` recibe {} argumento(s), no {}",
                        layer.params.len(),
                        values.len()
                    ),
                ));
            }
            let inst = layer.instrument.as_ref().map(|i| i.0.as_str()).or(cx.inst);
            if inst.is_none() {
                return Err(self.err(span, format!("la parte `{name}` no tiene instrumento: agrega `@instrumento` antes de `part {name}`")));
            }
            // Una parte solo ve sus parámetros, no las variables de quien la toca.
            let vars: BTreeMap<String, f64> = layer
                .params
                .iter()
                .map(|(p, _)| p.clone())
                .zip(values.iter().copied())
                .collect();
            let inner = Ctx {
                inst,
                vars: &vars,
                depth: cx.depth + 1,
            };
            out.push_at(0.0, self.sequence(&layer.body, inner)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest;
    use crate::parser::parse_program;

    const TOML: &str = "[project]\nbpm = 120\n[instruments.guitar]\ncolor = \"#E4572E\"\nwave = \"sin(x)\"\n[instruments.piano]\ncolor = \"#F3C969\"\nwave = \"sin(x)\"\n[instruments.kick]\ncolor = \"#2E86AB\"\nsample = \"k.wav\"\n";

    fn run(src: &str) -> Result<Score, Diagnostic> {
        let m = manifest::parse("quetz.toml", TOML).unwrap();
        evaluate("t.qtz", src, &parse_program("t.qtz", src)?, &m)
    }

    /// (inicio, midi) de cada evento.
    fn times(src: &str) -> Vec<(f64, i32)> {
        run(src)
            .unwrap()
            .events
            .iter()
            .map(|e| (e.start_ms, e.midi))
            .collect()
    }

    fn err(src: &str) -> String {
        run(src).unwrap_err().message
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
        let t: Vec<_> = s.events.iter().map(|e| (e.start_ms, e.midi)).collect();
        assert_eq!(t, vec![(0.0, 60), (2500.0, 62), (3000.0, 64)]);
        assert_eq!(s.events[1].vel, 0.5);
        assert_eq!(s.length_ms, 4000.0);
    }

    #[test]
    fn unidades_con_bpm() {
        let s = run("@guitar part m { do(1b) re(1/8) mi(1/4 + 100) }\nplay m").unwrap();
        let d: Vec<_> = s.events.iter().map(|e| e.dur_ms).collect();
        assert_eq!(d, vec![500.0, 250.0, 600.0]);
    }

    #[test]
    fn acorde_y_nota_midi() {
        let s = run("@piano part m { [do mi sol](2000, vel: 0.6) nota(61, 500) }\nplay m").unwrap();
        let t: Vec<_> = s
            .events
            .iter()
            .map(|e| (e.start_ms, e.midi, e.dur_ms, e.vel))
            .collect();
        assert_eq!(
            t,
            vec![
                (0.0, 60, 2000.0, 0.6),
                (0.0, 64, 2000.0, 0.6),
                (0.0, 67, 2000.0, 0.6),
                (2000.0, 61, 500.0, 0.8)
            ]
        );
    }

    #[test]
    fn algebra() {
        let base = "@guitar part a { do(100) re(100) }\n@piano part b { mi(300) }\n";
        assert_eq!(
            times(&format!("{base}play a >> b")),
            vec![(0.0, 60), (100.0, 62), (200.0, 64)]
        );
        assert_eq!(
            times(&format!("{base}play a & b")),
            vec![(0.0, 60), (0.0, 64), (100.0, 62)]
        );
        assert_eq!(times(&format!("{base}play a * 2")).len(), 4);
        assert_eq!(
            times(&format!("{base}play 2 * a >> b")).last(),
            Some(&(400.0, 64))
        );
        assert_eq!(
            times(&format!("{base}play a.up(12)")),
            vec![(0.0, 72), (100.0, 74)]
        );
        assert_eq!(
            times(&format!("{base}play a.speed(2) >> b")),
            vec![(0.0, 60), (50.0, 62), (100.0, 64)]
        );
        assert_eq!(
            times(&format!("{base}play a.at(1000)")),
            vec![(1000.0, 60), (1100.0, 62)]
        );
        let s = run(&format!("{base}play a.vel(0.5) & b.vel(2)")).unwrap();
        assert_eq!(
            s.events.iter().map(|e| e.vel).collect::<Vec<_>>(),
            vec![0.4, 1.0, 0.4]
        );
        let s = run(&format!("{base}play a.at(1000) >> b")).unwrap();
        assert_eq!(s.length_ms, 1500.0);
    }

    #[test]
    fn repeat_y_every() {
        assert_eq!(
            times("@guitar part m { repeat(3) { do(250) } re(1) }\nplay m").last(),
            Some(&(750.0, 62))
        );
        // Diez ciclos cada 1000 ms; el bloque ocupa 10 s exactos y lo siguiente empieza ahí.
        let s =
            run("@piano part m { every(1000, 10s) { do(500) re(300) } mi(1) }\nplay m").unwrap();
        assert_eq!(s.events.len(), 21);
        assert_eq!(
            (s.events[18].start_ms, s.events[19].start_ms),
            (9000.0, 9500.0)
        );
        assert_eq!(s.events[20].start_ms, 10_000.0);
        // Si el cuerpo dura más que el periodo, los ciclos se enciman y el total no se corta.
        let s = run("@piano part m { every(1000, 2500) { do(1500) } }\nplay m").unwrap();
        let t: Vec<_> = s.events.iter().map(|e| e.start_ms).collect();
        assert_eq!(t, vec![0.0, 1000.0, 2000.0]);
        assert_eq!(s.length_ms, 2500.0);
    }

    #[test]
    fn partes_con_parametros() {
        let src = "part sube(n, d) { do(d).up(n) }\n@guitar part m { sube(0, 100) sube(2, 200 * 2) }\nplay m";
        let s = run(src).unwrap();
        let t: Vec<_> = s
            .events
            .iter()
            .map(|e| (e.start_ms, e.midi, e.dur_ms))
            .collect();
        assert_eq!(t, vec![(0.0, 60, 100.0), (100.0, 62, 400.0)]);
        assert!(err("@guitar part s(n) { do(n) }\nplay s").contains("1 argumento"));
        assert!(err("@guitar part s(n, n) { do(n) }").contains("repetido"));
    }

    #[test]
    fn capas_y_seleccion() {
        let src = "@guitar part r { do(1000) }\n@piano part r { mi(500) mi(2000) }\n";
        let s = run(&format!("{src}play r\nplay r")).unwrap();
        assert_eq!(s.events.len(), 6);
        assert_eq!(s.length_ms, 5000.0);
        assert_eq!(s.events[3].start_ms, 2500.0);
        let s = run(&format!("{src}play r@piano")).unwrap();
        assert!(s.events.iter().all(|e| e.instrument == "piano"));
        assert_eq!(s.events.len(), 2);
        assert!(err(&format!("{src}play r@kick")).contains("no tiene una capa"));
    }

    #[test]
    fn sing_es_azucar() {
        assert_eq!(
            times("@guitar part m { sing(500, 200).re sing(100).mi }\nplay m"),
            vec![(500.0, 62), (700.0, 64)]
        );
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
        assert!(err("@guitar part r { do }\nplay r").contains("duración"));
        assert!(
            err("@guitar part r { do(1) }\n@guitar part r { re(1) }").contains("mismo instrumento")
        );
        assert!(err("@violin part r { do(1) }").contains("no está en quetz.toml"));
        assert!(err("@guitar part r { do(1, vel: 2) }\nplay r").contains("de 0 a 1"));
        assert!(err("@kick part r { do(1) }\nplay r").contains("sample"));
        assert!(err("@guitar part r { r }\nplay r").contains("anidadas"));
        assert!(err("play nada").contains("no es una parte"));
        assert!(err("@guitar part r { 3 }\nplay r").contains("no un número"));
        assert!(err("@guitar part r { do(1) >> 2 }\nplay r").contains("unen patrones"));
        assert!(err("@guitar part r { do(1).up(0.5) }\nplay r").contains("enteros"));
        assert!(err("@guitar part r { do(1).tempo(2) }\nplay r").contains("no tienen `.tempo`"));
        assert!(err("@guitar part r { repeat(2.5) { do(1) } }\nplay r").contains("entero"));
        assert!(err("@guitar part r { every(0, 1s) { do(1) } }\nplay r").contains("mayor que 0"));
        assert!(err("@guitar part r { nota(200, 1) }\nplay r").contains("0 a 127"));
        assert!(err("@guitar part sin { do(1) }").contains("función"));
        assert!(err("@guitar part every { do(1) }").contains("reservada"));
        assert!(err("@guitar part r { _(1, vel: 0.5) }\nplay r").contains("silencio"));
    }

    #[test]
    fn limite_de_eventos() {
        assert!(err("@guitar part r { repeat(2000000) { do(1) } }\nplay r").contains("eventos"));
    }

    #[test]
    fn sin_play_no_suena() {
        assert!(run("@guitar part r { do(1) }").unwrap().events.is_empty());
    }
}
