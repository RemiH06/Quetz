//! Evalúa un programa a partitura: una lista finita de eventos con tiempo absoluto.
//!
//! Las notas nacen sin instrumento; lo reciben al tocarse dentro de una parte decorada. Así un
//! `val motivo = la(5000)` del nivel superior suena con el instrumento de la parte que lo toca.

use std::cell::{Cell, OnceCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::diag::{Diagnostic, Span};
use crate::manifest::Manifest;
use crate::math;
use crate::parser::{Arg, BinOp, Expr, Func, Program, Stmt, UnOp};

/// Llamadas anidadas (partes y `fn`). Con `STACK_BYTES` de pila sobra; ver `lib.rs`.
const MAX_DEPTH: usize = 256;
/// RNF-02: pasos de evaluación, eventos y duración de la partitura.
const MAX_STEPS: u64 = 10_000_000;
const MAX_EVENTS: usize = 1_000_000;
const MAX_LENGTH_MS: f64 = 3_600_000.0;
const MAX_LIST: usize = 1_000_000;
const DEFAULT_VEL: f64 = 0.8;
/// Nombres con significado propio que no pueden usarse para partes, funciones ni variables.
const RESERVED: [&str; 18] = [
    "part", "play", "fn", "val", "var", "if", "else", "for", "in", "return", "true", "false",
    "nota", "sing", "len", "repeat", "every", "_",
];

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
    pub seed: u64,
}

/// Evento durante la evaluación: instrumento por índice, todavía opcional, y de dónde salió.
#[derive(Clone)]
struct PEvent {
    start: f64,
    dur: f64,
    midi: i32,
    vel: f64,
    inst: Option<usize>,
    /// La nota en el código, para los errores.
    origin: Span,
    /// La parte sin decorador más interna que la tocó, para el error de "sin instrumento".
    owner: Option<(usize, usize)>,
}

/// Un patrón con tiempos relativos a su propio inicio.
#[derive(Clone, Default)]
struct Pattern {
    events: Vec<PEvent>,
    length: f64,
}

impl Pattern {
    fn push_at(&mut self, offset: f64, other: Pattern) {
        self.events.extend(other.events.into_iter().map(|e| PEvent {
            start: e.start + offset,
            ..e
        }));
        self.length = self.length.max(offset + other.length);
    }

    fn map(mut self, f: impl Fn(&mut PEvent)) -> Pattern {
        self.events.iter_mut().for_each(f);
        self
    }
}

#[derive(Clone)]
enum Value {
    Num(f64),
    Bool(bool),
    Text(Rc<str>),
    /// Altura MIDI: `do4` sin paréntesis.
    Pitch(i32),
    Pat(Rc<Pattern>),
    List(Rc<Vec<Value>>),
    /// `sing(espera, dur)` esperando su nota: `sing(500, 200).do`.
    Sing {
        wait: f64,
        dur: f64,
    },
}

impl Value {
    fn kind(&self) -> &'static str {
        match self {
            Value::Num(_) => "un número",
            Value::Bool(_) => "un booleano",
            Value::Text(_) => "un texto",
            Value::Pitch(_) => "una altura",
            Value::Pat(_) => "un patrón",
            Value::List(_) => "una lista",
            Value::Sing { .. } => "un `sing` sin nota",
        }
    }

    fn pat(p: Pattern) -> Value {
        Value::Pat(Rc::new(p))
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

struct Slot {
    value: Value,
    mutable: bool,
}

/// Variables visibles: las globales (`val` del nivel superior) y los ámbitos locales anidados.
/// Una parte o `fn` empieza un `Env` nuevo: no ve las variables de quien la llama.
struct Env<'g> {
    /// Módulo cuyos `val` globales se ven aquí.
    module: usize,
    globals: &'g BTreeMap<String, Value>,
    scopes: Vec<BTreeMap<String, Slot>>,
    depth: usize,
}

impl Env<'_> {
    fn get(&self, name: &str) -> Option<&Value> {
        self.scopes
            .iter()
            .rev()
            .find_map(|s| s.get(name).map(|slot| &slot.value))
            .or_else(|| self.globals.get(name))
    }
}

/// Dónde corre un bloque: en una parte las expresiones suenan; en una `fn` solo cuenta `return`.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Part,
    Fn,
}

/// Un archivo `.qtz` ya parseado. El índice en la lista es su número de archivo (`Span::file`);
/// el 0 es el principal, el único cuyos `play` suenan.
pub struct Source {
    pub file: String,
    pub src: String,
    pub program: Program,
    /// Alias de `import` → número del módulo importado.
    pub imports: BTreeMap<String, usize>,
}

struct Module<'a> {
    file: &'a str,
    src: &'a str,
    program: &'a Program,
    imports: &'a BTreeMap<String, usize>,
    /// Nombre → índices en `program.parts` (las capas).
    parts: BTreeMap<&'a str, Vec<usize>>,
    fns: BTreeMap<&'a str, &'a Func>,
    /// Sus `val` globales; se evalúan antes que los del módulo que lo importa.
    globals: OnceCell<BTreeMap<String, Value>>,
}

struct Eval<'a> {
    modules: Vec<Module<'a>>,
    manifest: &'a Manifest,
    instruments: Vec<&'a str>,
    seed: u64,
    steps: Cell<u64>,
}

/// Evalúa un programa de un solo archivo, sin `import`.
pub fn evaluate(
    file: &str,
    src: &str,
    program: &Program,
    manifest: &Manifest,
    seed: u64,
) -> Result<Score, Diagnostic> {
    let source = Source {
        file: file.to_string(),
        src: src.to_string(),
        program: program.clone(),
        imports: BTreeMap::new(),
    };
    evaluate_modules(std::slice::from_ref(&source), manifest, seed)
}

/// Evalúa un proyecto: `sources[0]` es el archivo principal y el resto, sus módulos.
pub fn evaluate_modules(
    sources: &[Source],
    manifest: &Manifest,
    seed: u64,
) -> Result<Score, Diagnostic> {
    let mut ev = Eval {
        modules: sources
            .iter()
            .map(|s| Module {
                file: &s.file,
                src: &s.src,
                program: &s.program,
                imports: &s.imports,
                parts: BTreeMap::new(),
                fns: BTreeMap::new(),
                globals: OnceCell::new(),
            })
            .collect(),
        manifest,
        instruments: manifest.instruments.keys().map(String::as_str).collect(),
        seed,
        steps: Cell::new(0),
    };
    for m in 0..ev.modules.len() {
        ev.declare(m)?;
    }
    let mut order = Vec::new();
    post_order(sources, 0, &mut vec![false; sources.len()], &mut order);
    for m in order {
        let globals = ev.eval_globals(m)?;
        ev.modules[m]
            .globals
            .set(globals)
            .ok()
            .expect("cada módulo se evalúa una vez");
    }

    let globals = ev.modules[0].globals.get().expect("evaluado arriba");
    let env = Env {
        module: 0,
        globals,
        scopes: Vec::new(),
        depth: 0,
    };
    let mut song = Pattern::default();
    for play in &sources[0].program.plays {
        let p = ev.pattern(play, &env)?;
        song.push_at(song.length, p);
        ev.check_size(song.events.len(), song.length, play.span())?;
    }
    ev.finish(song)
}

/// Módulos en orden de dependencia: cada uno después de los que importa.
fn post_order(sources: &[Source], m: usize, seen: &mut Vec<bool>, out: &mut Vec<usize>) {
    if std::mem::replace(&mut seen[m], true) {
        return;
    }
    for &k in sources[m].imports.values() {
        post_order(sources, k, seen, out);
    }
    out.push(m);
}

impl Eval<'_> {
    /// Registra las partes y funciones de un módulo y valida sus nombres.
    fn declare(&mut self, m: usize) -> Result<(), Diagnostic> {
        let program = self.modules[m].program;
        let mut parts: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        let mut fns = BTreeMap::new();
        for (idx, part) in program.parts.iter().enumerate() {
            self.check_name(&part.name, part.name_span, "la parte")?;
            if let Some((inst, span)) = &part.instrument
                && !self.manifest.instruments.contains_key(inst)
            {
                return Err(self.err(
                    *span,
                    format!("el instrumento `{inst}` no está en quetz.toml"),
                ));
            }
            if part.reassign && part.instrument.is_none() {
                return Err(self.err(
                    part.name_span,
                    format!(
                        "`part {} = ...` reasigna el instrumento: ponle `@instrumento` antes",
                        part.name
                    ),
                ));
            }
            let layers = parts.entry(part.name.as_str()).or_default();
            let same = |i: &usize| {
                program.parts[*i].instrument.as_ref().map(|x| &x.0)
                    == part.instrument.as_ref().map(|x| &x.0)
            };
            if layers.iter().any(same) {
                return Err(self.err(
                    part.name_span,
                    format!("ya hay una parte `{}` con ese mismo instrumento", part.name),
                ));
            }
            layers.push(idx);
        }
        for f in &program.fns {
            self.check_name(&f.name, f.name_span, "la función")?;
            if parts.contains_key(f.name.as_str()) || fns.insert(f.name.as_str(), f).is_some() {
                return Err(self.err(
                    f.name_span,
                    format!("ya hay una parte o función llamada `{}`", f.name),
                ));
            }
        }
        for import in &program.imports {
            if parts.contains_key(import.alias.as_str()) || fns.contains_key(import.alias.as_str())
            {
                return Err(self.err(
                    import.span,
                    format!(
                        "`{}` ya es una parte o función; usa otro alias con `as`",
                        import.alias
                    ),
                ));
            }
        }
        self.modules[m].parts = parts;
        self.modules[m].fns = fns;
        for part in &program.parts {
            self.check_params(&part.params)?;
        }
        for f in &program.fns {
            self.check_params(&f.params)?;
        }
        Ok(())
    }

    fn eval_globals(&self, m: usize) -> Result<BTreeMap<String, Value>, Diagnostic> {
        let mut globals = BTreeMap::new();
        for stmt in &self.modules[m].program.globals {
            let Stmt::Let {
                name,
                name_span,
                value,
                ..
            } = stmt
            else {
                unreachable!("el parser solo deja `val` en el nivel superior")
            };
            self.check_var(name, *name_span)?;
            if globals.contains_key(name) {
                return Err(self.err(*name_span, format!("`{name}` ya está definido")));
            }
            let env = Env {
                module: m,
                globals: &globals,
                scopes: Vec::new(),
                depth: 0,
            };
            let v = self.value(value, &env)?;
            globals.insert(name.clone(), v);
        }
        Ok(globals)
    }
}

impl Eval<'_> {
    /// El módulo donde está escrito el código de `span`.
    fn module(&self, span: Span) -> &Module<'_> {
        &self.modules[span.file]
    }

    fn err(&self, span: Span, msg: String) -> Diagnostic {
        let m = self.module(span);
        Diagnostic::new(m.file, m.src, span, msg)
    }

    /// Un paso de evaluación; corta los ciclos y recursiones sin fin (RNF-02).
    fn tick(&self, span: Span) -> Result<(), Diagnostic> {
        let n = self.steps.get() + 1;
        self.steps.set(n);
        if n > MAX_STEPS {
            return Err(self.err(
                span,
                format!(
                    "el programa pasó de {MAX_STEPS} pasos: ¿un ciclo o una recursión sin fin?"
                ),
            ));
        }
        Ok(())
    }

    fn check_size(&self, events: usize, length: f64, span: Span) -> Result<(), Diagnostic> {
        if events > MAX_EVENTS {
            return Err(self.err(span, format!("la partitura pasa de {MAX_EVENTS} eventos")));
        }
        if length > MAX_LENGTH_MS {
            return Err(self.err(span, "la partitura pasa de 1 hora".into()));
        }
        Ok(())
    }

    fn check_name(&self, name: &str, span: Span, what: &str) -> Result<(), Diagnostic> {
        let reason = if note_midi(name).is_some() {
            "es una nota"
        } else if RESERVED.contains(&name) {
            "es una palabra reservada"
        } else if math::call(name, &[], 0).is_some() || math::constant(name).is_some() {
            "es una función o constante matemática"
        } else {
            return Ok(());
        };
        Err(self.err(
            span,
            format!("`{name}` {reason}; elige otro nombre para {what}"),
        ))
    }

    fn check_params(&self, params: &[(String, Span)]) -> Result<(), Diagnostic> {
        for (i, (p, span)) in params.iter().enumerate() {
            self.check_var(p, *span)?;
            if params[..i].iter().any(|(q, _)| q == p) {
                return Err(self.err(*span, format!("el parámetro `{p}` está repetido")));
            }
        }
        Ok(())
    }

    fn check_var(&self, name: &str, span: Span) -> Result<(), Diagnostic> {
        self.check_name(name, span, "la variable")?;
        let m = self.module(span);
        if m.parts.contains_key(name) || m.fns.contains_key(name) || m.imports.contains_key(name) {
            return Err(self.err(
                span,
                format!("`{name}` ya es una parte o función; elige otro nombre"),
            ));
        }
        Ok(())
    }

    /// Asigna instrumentos finales, valida y ordena.
    fn finish(&self, song: Pattern) -> Result<Score, Diagnostic> {
        let mut events = Vec::with_capacity(song.events.len());
        for e in song.events {
            let Some(inst) = e.inst else {
                return Err(match e.owner {
                    Some((m, i)) => {
                        let part = &self.modules[m].program.parts[i];
                        let name = &part.name;
                        self.err(part.name_span, format!("la parte `{name}` no tiene instrumento: agrega `@instrumento` antes de `part {name}`"))
                    }
                    None => self.err(e.origin, "esta nota no tiene instrumento: tócala dentro de una parte con `@instrumento`".into()),
                });
            };
            let name = self.instruments[inst];
            if !(0..=127).contains(&e.midi) {
                return Err(self.err(
                    e.origin,
                    format!("la altura MIDI {} queda fuera de 0 a 127", e.midi),
                ));
            }
            events.push(Event {
                start_ms: e.start,
                dur_ms: e.dur,
                midi: e.midi,
                vel: e.vel,
                instrument: name.to_string(),
            });
        }
        events.sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms));
        Ok(Score {
            events,
            length_ms: song.length,
            seed: self.seed,
        })
    }

    // ---- sentencias ----

    /// Ejecuta un bloque en un ámbito nuevo. En modo `Part`, los patrones se encadenan en `acc`.
    /// Devuelve `Some` si se ejecutó un `return`.
    fn exec(
        &self,
        body: &[Stmt],
        env: &mut Env,
        mode: Mode,
        acc: &mut Pattern,
    ) -> Result<Option<Value>, Diagnostic> {
        env.scopes.push(BTreeMap::new());
        let out = self.exec_stmts(body, env, mode, acc);
        env.scopes.pop();
        out
    }

    fn exec_stmts(
        &self,
        body: &[Stmt],
        env: &mut Env,
        mode: Mode,
        acc: &mut Pattern,
    ) -> Result<Option<Value>, Diagnostic> {
        for stmt in body {
            match stmt {
                Stmt::Let {
                    name,
                    name_span,
                    mutable,
                    value,
                } => {
                    self.tick(*name_span)?;
                    self.check_var(name, *name_span)?;
                    let v = self.value(value, env)?;
                    let scope = env.scopes.last_mut().expect("exec abre un ámbito");
                    if scope.contains_key(name) {
                        return Err(self.err(
                            *name_span,
                            format!("`{name}` ya está definido en este bloque"),
                        ));
                    }
                    scope.insert(
                        name.clone(),
                        Slot {
                            value: v,
                            mutable: *mutable,
                        },
                    );
                }
                Stmt::Assign {
                    name,
                    name_span,
                    value,
                } => {
                    self.tick(*name_span)?;
                    let v = self.value(value, env)?;
                    match env.scopes.iter_mut().rev().find_map(|s| s.get_mut(name)) {
                        Some(slot) if slot.mutable => slot.value = v,
                        Some(_) => {
                            return Err(self.err(
                                *name_span,
                                format!("`{name}` es `val` y no cambia; decláralo con `var`"),
                            ));
                        }
                        None if env.globals.contains_key(name) => {
                            return Err(self.err(
                                *name_span,
                                format!("`{name}` es un `val` global y no cambia"),
                            ));
                        }
                        None => {
                            return Err(self.err(
                                *name_span,
                                format!(
                                    "`{name}` no está definido; decláralo con `var {name} = ...`"
                                ),
                            ));
                        }
                    }
                }
                Stmt::If {
                    cond,
                    then,
                    otherwise,
                } => {
                    let branch = match self.value(cond, env)? {
                        Value::Bool(true) => then,
                        Value::Bool(false) => otherwise,
                        v => {
                            return Err(self.err(
                                cond.span(),
                                format!("la condición debe ser verdadera o falsa, no {}", v.kind()),
                            ));
                        }
                    };
                    if let Some(r) = self.exec(branch, env, mode, acc)? {
                        return Ok(Some(r));
                    }
                }
                Stmt::For {
                    var,
                    var_span,
                    iter,
                    body,
                } => {
                    self.check_var(var, *var_span)?;
                    let items = match self.value(iter, env)? {
                        Value::List(items) => items,
                        v => {
                            return Err(self.err(
                                iter.span(),
                                format!(
                                    "`for` recorre una lista o un rango (`0..4`), no {}",
                                    v.kind()
                                ),
                            ));
                        }
                    };
                    for item in items.iter() {
                        self.tick(*var_span)?;
                        let mut scope = BTreeMap::new();
                        scope.insert(
                            var.clone(),
                            Slot {
                                value: item.clone(),
                                mutable: false,
                            },
                        );
                        env.scopes.push(scope);
                        let r = self.exec(body, env, mode, acc);
                        env.scopes.pop();
                        if let Some(r) = r? {
                            return Ok(Some(r));
                        }
                    }
                }
                Stmt::Return { value, span } => {
                    if mode == Mode::Part {
                        return Err(self.err(*span, "`return` solo va dentro de una `fn`".into()));
                    }
                    return Ok(Some(self.value(value, env)?));
                }
                Stmt::Expr(e) => {
                    let v = self.value(e, env)?;
                    if mode == Mode::Fn {
                        return Err(self.err(
                            e.span(),
                            "una `fn` no toca notas: devuelve el valor con `return`".into(),
                        ));
                    }
                    let p = self.as_pattern(v, e.span())?;
                    acc.push_at(acc.length, p);
                    self.check_size(acc.events.len(), acc.length, e.span())?;
                }
            }
        }
        Ok(None)
    }

    // ---- expresiones ----

    fn as_pattern(&self, v: Value, span: Span) -> Result<Pattern, Diagnostic> {
        match v {
            Value::Pat(p) => Ok(Rc::unwrap_or_clone(p)),
            Value::Pitch(_) => Err(self.err(
                span,
                "es una altura; para tocarla dale duración, como `do(500)`".into(),
            )),
            Value::Sing { .. } => Err(self.err(
                span,
                "a `sing(...)` le falta la nota: `sing(500).do`".into(),
            )),
            v => Err(self.err(
                span,
                format!(
                    "aquí va un patrón (notas, silencios o partes), no {}",
                    v.kind()
                ),
            )),
        }
    }

    fn pattern(&self, e: &Expr, env: &Env) -> Result<Pattern, Diagnostic> {
        let v = self.value(e, env)?;
        self.as_pattern(v, e.span())
    }

    fn number(&self, e: &Expr, env: &Env) -> Result<f64, Diagnostic> {
        match self.value(e, env)? {
            Value::Num(n) => Ok(n),
            v => Err(self.err(e.span(), format!("aquí va un número, no {}", v.kind()))),
        }
    }

    /// Entero en `[-limit, limit]`, para transposiciones, índices y repeticiones.
    fn integer(&self, x: f64, limit: f64, span: Span, what: &str) -> Result<i64, Diagnostic> {
        if libm::floor(x) == x && libm::fabs(x) <= limit {
            Ok(x as i64)
        } else {
            Err(self.err(
                span,
                format!("{what} debe ser un entero de magnitud hasta {limit}, no {x}"),
            ))
        }
    }

    fn repeat(&self, p: Pattern, n: f64, span: Span) -> Result<Pattern, Diagnostic> {
        if !(n >= 0.0 && libm::floor(n) == n) {
            return Err(self.err(
                span,
                format!("las repeticiones son un entero mayor o igual a 0, no {n}"),
            ));
        }
        self.check_size(
            p.events.len().saturating_mul(n as usize),
            p.length * n,
            span,
        )?;
        let mut out = Pattern::default();
        for _ in 0..n as usize {
            self.tick(span)?;
            out.push_at(out.length, p.clone());
        }
        Ok(out)
    }

    fn value(&self, e: &Expr, env: &Env) -> Result<Value, Diagnostic> {
        self.tick(e.span())?;
        match e {
            Expr::Num { value, unit, span } => {
                math::to_ms(*value, unit.as_deref(), self.manifest.bpm)
                    .map(Value::Num)
                    .map_err(|m| self.err(*span, m))
            }
            Expr::Bool { value, .. } => Ok(Value::Bool(*value)),
            Expr::Text { value, .. } => Ok(Value::Text(value.as_str().into())),
            Expr::Ident { name, span } => {
                if let Some(v) = env.get(name) {
                    Ok(v.clone())
                } else if self.module(*span).parts.contains_key(name.as_str()) {
                    self.play_part(span.file, name, *span, Vec::new(), None, env)
                        .map(Value::pat)
                } else if let Some(c) = math::constant(name) {
                    Ok(Value::Num(c))
                } else if let Some(m) = note_midi(name) {
                    Ok(Value::Pitch(m))
                } else if name == "_" {
                    Err(self.err(*span, "el silencio necesita duración, como `_(500)`".into()))
                } else if self.module(*span).imports.contains_key(name) {
                    Err(self.err(
                        *span,
                        format!("`{name}` es un módulo: usa una de sus partes, como `{name}.riff`"),
                    ))
                } else if self.module(*span).fns.contains_key(name.as_str()) {
                    Err(self.err(
                        *span,
                        format!("`{name}` es una función: llámala con paréntesis"),
                    ))
                } else {
                    Err(self.err(*span, format!("`{name}` no está definido")))
                }
            }
            Expr::Unary { op, expr, span } => match (op, self.value(expr, env)?) {
                (UnOp::Neg, Value::Num(n)) => Ok(Value::Num(-n)),
                (UnOp::Not, Value::Bool(b)) => Ok(Value::Bool(!b)),
                (UnOp::Neg, v) => {
                    Err(self.err(*span, format!("`-` va con números, no con {}", v.kind())))
                }
                (UnOp::Not, v) => {
                    Err(self.err(*span, format!("`!` va con booleanos, no con {}", v.kind())))
                }
            },
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => self.binary(*op, left, right, *span, env),
            Expr::Call {
                name,
                name_span,
                args,
                span,
            } => self.call(name, *name_span, args, *span, env),
            Expr::List { items, .. } => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.value(item, env)?);
                }
                Ok(Value::List(Rc::new(out)))
            }
            Expr::Apply { target, args, span } => {
                let v = self.value(target, env)?;
                self.apply(v, args, *span, env)
            }
            Expr::Index {
                target,
                index,
                span,
            } => {
                let Value::List(items) = self.value(target, env)? else {
                    return Err(self.err(target.span(), "solo las listas tienen índices".into()));
                };
                let i = self.number(index, env)?;
                let i = self.integer(i, MAX_LIST as f64, index.span(), "el índice")?;
                usize::try_from(i)
                    .ok()
                    .and_then(|i| items.get(i).cloned())
                    .ok_or_else(|| {
                        self.err(
                            *span,
                            format!("índice {i} fuera de la lista de {} elementos", items.len()),
                        )
                    })
            }
            Expr::Block {
                name,
                name_span,
                args,
                body,
                span,
            } => {
                let mut nums = Vec::with_capacity(args.len());
                for a in args {
                    if let Some((_, s)) = &a.name {
                        return Err(
                            self.err(*s, format!("`{name}` no recibe argumentos con nombre"))
                        );
                    }
                    nums.push((self.number(&a.value, env)?, a.value.span()));
                }
                // El cuerpo ve las variables de alrededor, pero no las puede reasignar.
                let mut inner = Env {
                    module: env.module,
                    globals: env.globals,
                    scopes: Vec::new(),
                    depth: env.depth,
                };
                inner.scopes.extend(env.scopes.iter().map(|s| {
                    s.iter()
                        .map(|(k, v)| {
                            (
                                k.clone(),
                                Slot {
                                    value: v.value.clone(),
                                    mutable: false,
                                },
                            )
                        })
                        .collect()
                }));
                let mut body_pat = Pattern::default();
                self.exec(body, &mut inner, Mode::Part, &mut body_pat)?;
                match (name.as_str(), nums.as_slice()) {
                    ("repeat", [(n, _)]) => self.repeat(body_pat, *n, *span).map(Value::pat),
                    ("every", [(period, ps), (total, ts)]) => {
                        if !(period.is_finite() && *period > 0.0) {
                            return Err(self.err(*ps, "el periodo de `every` debe ser mayor que 0".into()));
                        }
                        let total = self.duration((*total, *ts))?;
                        let cycles = libm::ceil(total / period) as usize;
                        self.check_size(body_pat.events.len().saturating_mul(cycles), total, *span)?;
                        let mut out = Pattern::default();
                        for k in 0..cycles {
                            self.tick(*span)?;
                            out.push_at(k as f64 * period, body_pat.clone());
                        }
                        // El bloque ocupa exactamente `total`; lo que se pasa se encima con lo que sigue.
                        out.length = total;
                        Ok(Value::pat(out))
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
            } => match self.import_of(target, env) {
                Some(k) => self.member(k, name, *name_span, args.as_deref(), env),
                None => self.method(target, name, *name_span, args.as_deref(), *span, env),
            },
            Expr::Layer {
                target,
                instrument,
                instrument_span,
                ..
            } => {
                // `riff@piano`, `riff(2)@piano` o, de otro módulo, `samp.riff@bass`.
                let (m, name, span, args): (usize, &String, Span, &[Arg]) = match target.as_ref() {
                    Expr::Ident { name, span } => (span.file, name, *span, &[]),
                    Expr::Call {
                        name,
                        name_span,
                        args,
                        ..
                    } => (name_span.file, name, *name_span, args),
                    Expr::Method {
                        target: alias,
                        name,
                        name_span,
                        args,
                        ..
                    } if self.import_of(alias, env).is_some() => {
                        let k = self.import_of(alias, env).expect("comprobado");
                        (k, name, *name_span, args.as_deref().unwrap_or(&[]))
                    }
                    other => {
                        return Err(self.err(
                            other.span(),
                            "`@` elige la capa de una parte: `riff@piano`".into(),
                        ));
                    }
                };
                if !self.modules[m].parts.contains_key(name.as_str()) {
                    return Err(self.err(span, format!("no hay ninguna parte llamada `{name}`")));
                }
                let values =
                    self.positional(args, env, "los argumentos de una parte van sin nombre")?;
                self.play_part(
                    m,
                    name,
                    span,
                    values,
                    Some((instrument, *instrument_span)),
                    env,
                )
                .map(Value::pat)
            }
        }
    }

    fn binary(
        &self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        span: Span,
        env: &Env,
    ) -> Result<Value, Diagnostic> {
        use Value::*;
        if matches!(op, BinOp::And | BinOp::Or) {
            let bool_of = |e: &Expr| match self.value(e, env)? {
                Bool(b) => Ok(b),
                v => Err(self.err(
                    e.span(),
                    format!("`&&` y `||` van con booleanos, no con {}", v.kind()),
                )),
            };
            let l = bool_of(left)?;
            // Cortocircuito: el lado derecho solo se evalúa si hace falta.
            return Ok(Bool(if op == BinOp::And {
                l && bool_of(right)?
            } else {
                l || bool_of(right)?
            }));
        }
        let (l, r) = (self.value(left, env)?, self.value(right, env)?);
        let pitch_step = |n: f64| self.integer(n, 1000.0, right.span(), "el intervalo");
        Ok(match (op, l, r) {
            (BinOp::Seq, Pat(a), Pat(b)) => {
                let mut a = Rc::unwrap_or_clone(a);
                a.push_at(a.length, Rc::unwrap_or_clone(b));
                self.check_size(a.events.len(), a.length, span)?;
                Value::pat(a)
            }
            (BinOp::Par, Pat(a), Pat(b)) => {
                let mut a = Rc::unwrap_or_clone(a);
                a.push_at(0.0, Rc::unwrap_or_clone(b));
                self.check_size(a.events.len(), a.length, span)?;
                Value::pat(a)
            }
            (BinOp::Mul, Pat(p), Num(n)) | (BinOp::Mul, Num(n), Pat(p)) => {
                Value::pat(self.repeat(Rc::unwrap_or_clone(p), n, span)?)
            }
            (BinOp::Range, Num(a), Num(b)) => {
                let a = self.integer(a, 1e15, left.span(), "el inicio del rango")?;
                let b = self.integer(b, 1e15, right.span(), "el fin del rango")?;
                if b - a > MAX_LIST as i64 {
                    return Err(self.err(span, format!("el rango pasa de {MAX_LIST} elementos")));
                }
                List(Rc::new((a..b).map(|i| Num(i as f64)).collect()))
            }
            (BinOp::Add, Pitch(p), Num(n)) | (BinOp::Add, Num(n), Pitch(p)) => {
                Pitch(p.saturating_add(pitch_step(n)? as i32))
            }
            (BinOp::Sub, Pitch(p), Num(n)) => Pitch(p.saturating_sub(pitch_step(n)? as i32)),
            (BinOp::Sub, Pitch(a), Pitch(b)) => Num(f64::from(a) - f64::from(b)),
            (BinOp::Add, Text(a), Text(b)) => Text(format!("{a}{b}").into()),
            (BinOp::Add, List(a), List(b)) => {
                if a.len() + b.len() > MAX_LIST {
                    return Err(self.err(span, format!("la lista pasa de {MAX_LIST} elementos")));
                }
                List(Rc::new(a.iter().chain(b.iter()).cloned().collect()))
            }
            (BinOp::Eq | BinOp::Ne, a, b) => {
                let eq = match (&a, &b) {
                    (Num(x), Num(y)) => x == y,
                    (Bool(x), Bool(y)) => x == y,
                    (Text(x), Text(y)) => x == y,
                    (Pitch(x), Pitch(y)) => x == y,
                    _ => {
                        return Err(self.err(
                            span,
                            format!("no se puede comparar {} con {}", a.kind(), b.kind()),
                        ));
                    }
                };
                Bool(eq == (op == BinOp::Eq))
            }
            (BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge, a, b) => {
                let (x, y) = match (&a, &b) {
                    (Num(x), Num(y)) => (*x, *y),
                    (Pitch(x), Pitch(y)) => (f64::from(*x), f64::from(*y)),
                    _ => {
                        return Err(self.err(
                            span,
                            format!("no se puede ordenar {} con {}", a.kind(), b.kind()),
                        ));
                    }
                };
                Bool(match op {
                    BinOp::Lt => x < y,
                    BinOp::Le => x <= y,
                    BinOp::Gt => x > y,
                    _ => x >= y,
                })
            }
            (op, Num(a), Num(b)) if math::arith(op, a, b).is_some() => {
                Num(math::arith(op, a, b).expect("comprobado"))
            }
            (BinOp::Seq | BinOp::Par, ..) => {
                return Err(self.err(span, "`>>` y `&` unen patrones".into()));
            }
            (_, a, b) => {
                return Err(self.err(
                    span,
                    format!("esta operación no va entre {} y {}", a.kind(), b.kind()),
                ));
            }
        })
    }

    fn method(
        &self,
        target: &Expr,
        name: &str,
        name_span: Span,
        args: Option<&[Arg]>,
        span: Span,
        env: &Env,
    ) -> Result<Value, Diagnostic> {
        match (self.value(target, env)?, args) {
            (Value::Sing { wait, dur }, None) => {
                let midi = note_midi(name)
                    .ok_or_else(|| self.err(name_span, format!("`{name}` no es una nota")))?;
                let ev = PEvent {
                    start: wait,
                    ..self.note(midi, dur, DEFAULT_VEL, span)
                };
                Ok(Value::pat(Pattern {
                    events: vec![ev],
                    length: wait + dur,
                }))
            }
            (Value::Pat(p), Some(args)) => {
                let p = Rc::unwrap_or_clone(p);
                let [Arg { name: None, value }] = args else {
                    return Err(self.err(span, format!("`.{name}` recibe un número")));
                };
                let (x, xs) = (self.number(value, env)?, value.span());
                let p = match name {
                    "up" => {
                        let n = self.integer(x, 1000.0, xs, "`.up`")? as i32;
                        p.map(|e| e.midi = e.midi.saturating_add(n))
                    }
                    "speed" if x.is_finite() && x > 0.0 => Pattern {
                        length: p.length / x,
                        ..p.map(|e| {
                            e.start /= x;
                            e.dur /= x;
                        })
                    },
                    "speed" => {
                        return Err(self.err(xs, "`.speed` necesita un factor mayor que 0".into()));
                    }
                    "at" => {
                        let x = self.duration((x, xs))?;
                        let mut out = Pattern::default();
                        out.push_at(x, p);
                        out
                    }
                    "vel" if x.is_finite() && x >= 0.0 => {
                        p.map(|e| e.vel = libm::fmin(e.vel * x, 1.0))
                    }
                    "vel" => {
                        return Err(
                            self.err(xs, "`.vel` necesita un factor mayor o igual a 0".into())
                        );
                    }
                    _ => return Err(self.err(
                        name_span,
                        format!(
                            "los patrones no tienen `.{name}`: usa `.up`, `.speed`, `.at` o `.vel`"
                        ),
                    )),
                };
                self.check_size(p.events.len(), p.length, span)?;
                Ok(Value::pat(p))
            }
            (Value::Sing { .. }, Some(_)) => Err(self.err(
                name_span,
                "después de `sing(...)` va una nota sin paréntesis: `sing(500).do`".into(),
            )),
            (Value::Pat(_), None) => Err(self.err(
                name_span,
                format!("`.{name}` necesita paréntesis, como `.{name}(2)`"),
            )),
            (v, _) => Err(self.err(target.span(), format!("{} no tiene métodos", v.kind()))),
        }
    }

    /// Llamar un valor: una altura da una nota y una lista de alturas, un acorde.
    fn apply(&self, v: Value, args: &[Arg], span: Span, env: &Env) -> Result<Value, Diagnostic> {
        let pitches: Vec<i32> = match &v {
            Value::Pitch(m) => vec![*m],
            Value::List(items) => items
                .iter()
                .map(|i| match i {
                    Value::Pitch(m) => Ok(*m),
                    other => Err(self.err(
                        span,
                        format!("un acorde lleva alturas, no {}", other.kind()),
                    )),
                })
                .collect::<Result<_, _>>()?,
            other => {
                return Err(self.err(
                    span,
                    format!("{} no se puede tocar con `( )`", other.kind()),
                ));
            }
        };
        let (pos, vel) = self.event_args(
            args,
            1,
            "una nota o acorde recibe su duración y, opcional, `vel:`",
            span,
            env,
        )?;
        let dur = self.duration(pos[0])?;
        let vel = vel.unwrap_or(DEFAULT_VEL);
        let events = pitches
            .into_iter()
            .map(|m| self.note(m, dur, vel, span))
            .collect();
        Ok(Value::pat(Pattern {
            events,
            length: dur,
        }))
    }

    fn call(
        &self,
        name: &str,
        name_span: Span,
        args: &[Arg],
        span: Span,
        env: &Env,
    ) -> Result<Value, Diagnostic> {
        if name == "_" {
            let (pos, vel) =
                self.event_args(args, 1, "un silencio recibe solo su duración", span, env)?;
            if vel.is_some() {
                return Err(self.err(span, "un silencio no lleva `vel`".into()));
            }
            let length = self.duration(pos[0])?;
            return Ok(Value::pat(Pattern {
                events: Vec::new(),
                length,
            }));
        }
        if let Some(midi) = note_midi(name) {
            return self.apply(Value::Pitch(midi), args, span, env);
        }
        if let Some(v) = env.get(name) {
            return self.apply(v.clone(), args, span, env);
        }
        match name {
            "nota" => {
                let (pos, vel) = self.event_args(
                    args,
                    2,
                    "uso: `nota(midi, duración)` y, opcional, `vel:`",
                    span,
                    env,
                )?;
                let (m, ms) = pos[0];
                let m = self.integer(m, 127.0, ms, "la altura MIDI")?;
                if m < 0 {
                    return Err(self.err(ms, "la altura MIDI va de 0 a 127".into()));
                }
                let dur = self.duration(pos[1])?;
                let ev = self.note(m as i32, dur, vel.unwrap_or(DEFAULT_VEL), span);
                Ok(Value::pat(Pattern {
                    events: vec![ev],
                    length: dur,
                }))
            }
            "sing" => {
                let (pos, vel) = self.event_args(args, usize::MAX, "", span, env)?;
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
            "len" => {
                let [Arg { name: None, value }] = args else {
                    return Err(self.err(span, "uso: `len(lista)`".into()));
                };
                match self.value(value, env)? {
                    Value::List(items) => Ok(Value::Num(items.len() as f64)),
                    Value::Text(t) => Ok(Value::Num(t.chars().count() as f64)),
                    v => Err(self.err(
                        value.span(),
                        format!("`len` mide listas y textos, no {}", v.kind()),
                    )),
                }
            }
            _ if self.module(name_span).fns.contains_key(name) => {
                let values =
                    self.positional(args, env, "los argumentos de una función van sin nombre")?;
                let f = self.module(name_span).fns[name];
                self.call_fn(name_span.file, f, values, name_span, env)
            }
            _ if self.module(name_span).parts.contains_key(name) => {
                let values =
                    self.positional(args, env, "los argumentos de una parte van sin nombre")?;
                self.play_part(name_span.file, name, name_span, values, None, env)
                    .map(Value::pat)
            }
            _ => {
                let mut values = Vec::with_capacity(args.len());
                for a in args {
                    if let Some((_, s)) = &a.name {
                        return Err(self.err(
                            *s,
                            "las funciones matemáticas no reciben argumentos con nombre".into(),
                        ));
                    }
                    values.push(self.number(&a.value, env)?);
                }
                match math::call(name, &values, self.seed) {
                    Some(r) => r.map(Value::Num).map_err(|m| self.err(span, m)),
                    None => Err(self.err(
                        name_span,
                        format!("`{name}` no es una nota, parte, función ni variable"),
                    )),
                }
            }
        }
    }

    fn positional(
        &self,
        args: &[Arg],
        env: &Env,
        named_msg: &str,
    ) -> Result<Vec<Value>, Diagnostic> {
        let mut values = Vec::with_capacity(args.len());
        for a in args {
            if let Some((_, s)) = &a.name {
                return Err(self.err(*s, named_msg.to_string()));
            }
            values.push(self.value(&a.value, env)?);
        }
        Ok(values)
    }

    /// Argumentos posicionales numéricos (exactamente `n`, o los que haya si `n` es `usize::MAX`)
    /// y `vel:` opcional.
    fn event_args(
        &self,
        args: &[Arg],
        n: usize,
        usage: &str,
        span: Span,
        env: &Env,
    ) -> Result<EventArgs, Diagnostic> {
        let mut pos = Vec::new();
        let mut vel = None;
        for a in args {
            match &a.name {
                None => pos.push((self.number(&a.value, env)?, a.value.span())),
                Some((k, _)) if k == "vel" => {
                    let v = self.number(&a.value, env)?;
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
        if ms.is_finite() && (0.0..=MAX_LENGTH_MS).contains(&ms) {
            Ok(ms)
        } else {
            Err(self.err(
                span,
                format!("la duración debe ir de 0 ms a 1 hora, no {ms}"),
            ))
        }
    }

    fn note(&self, midi: i32, dur: f64, vel: f64, span: Span) -> PEvent {
        PEvent {
            start: 0.0,
            dur,
            midi,
            vel,
            inst: None,
            origin: span,
            owner: None,
        }
    }

    fn enter(&self, env: &Env, span: Span) -> Result<usize, Diagnostic> {
        if env.depth >= MAX_DEPTH {
            return Err(self.err(
                span,
                format!("más de {MAX_DEPTH} llamadas anidadas: ¿una recursión sin fin?"),
            ));
        }
        Ok(env.depth + 1)
    }

    /// `Env` nuevo para el cuerpo de una parte o `fn` del módulo `m`: solo ve sus parámetros y
    /// los `val` globales de su propio módulo.
    fn bind<'g>(
        &'g self,
        m: usize,
        params: &[(String, Span)],
        values: Vec<Value>,
        depth: usize,
        env: &Env<'g>,
    ) -> Env<'g> {
        // Mientras se evalúan los `val` de un módulo, sus globales todavía no están cerradas.
        let globals = if m == env.module {
            env.globals
        } else {
            self.modules[m]
                .globals
                .get()
                .expect("los módulos importados se evalúan antes")
        };
        let scope = params
            .iter()
            .zip(values)
            .map(|((p, _), value)| {
                (
                    p.clone(),
                    Slot {
                        value,
                        mutable: false,
                    },
                )
            })
            .collect();
        Env {
            module: m,
            globals,
            scopes: vec![scope],
            depth,
        }
    }

    /// Si `e` es el alias de un `import` (y no una variable), el número del módulo.
    fn import_of(&self, e: &Expr, env: &Env) -> Option<usize> {
        match e {
            Expr::Ident { name, span } if env.get(name).is_none() => {
                self.module(*span).imports.get(name).copied()
            }
            _ => None,
        }
    }

    /// `alias.nombre` o `alias.nombre(args)`: una parte, función o `val` del módulo `k`.
    fn member(
        &self,
        k: usize,
        name: &str,
        span: Span,
        args: Option<&[Arg]>,
        env: &Env,
    ) -> Result<Value, Diagnostic> {
        let module = &self.modules[k];
        let values = self.positional(args.unwrap_or(&[]), env, "los argumentos van sin nombre")?;
        if module.parts.contains_key(name) {
            return self
                .play_part(k, name, span, values, None, env)
                .map(Value::pat);
        }
        if let Some(f) = module.fns.get(name) {
            if args.is_none() {
                return Err(self.err(
                    span,
                    format!("`{name}` es una función: llámala con paréntesis"),
                ));
            }
            return self.call_fn(k, f, values, span, env);
        }
        match (module.globals.get().and_then(|g| g.get(name)), args) {
            (Some(v), None) => Ok(v.clone()),
            (Some(v), Some(a)) => self.apply(v.clone(), a, span, env),
            (None, _) => Err(self.err(
                span,
                format!(
                    "{} no tiene una parte, función ni `val` llamada `{name}`",
                    module.file
                ),
            )),
        }
    }

    fn call_fn(
        &self,
        m: usize,
        f: &Func,
        values: Vec<Value>,
        span: Span,
        env: &Env,
    ) -> Result<Value, Diagnostic> {
        let depth = self.enter(env, span)?;
        if f.params.len() != values.len() {
            return Err(self.err(
                span,
                format!(
                    "`{}` recibe {} argumento(s), no {}",
                    f.name,
                    f.params.len(),
                    values.len()
                ),
            ));
        }
        let mut inner = self.bind(m, &f.params, values, depth, env);
        let mut unused = Pattern::default();
        self.exec(&f.body, &mut inner, Mode::Fn, &mut unused)?
            .ok_or_else(|| self.err(span, format!("`{}` terminó sin `return`", f.name)))
    }

    /// Toca las capas de la parte `name` del módulo `m` (todas, o solo la de `only`).
    fn play_part(
        &self,
        m: usize,
        name: &str,
        span: Span,
        values: Vec<Value>,
        only: Option<(&String, Span)>,
        env: &Env,
    ) -> Result<Pattern, Diagnostic> {
        let depth = self.enter(env, span)?;
        let program = self.modules[m].program;
        let layers: Vec<usize> = self.modules[m].parts[name]
            .iter()
            .copied()
            .filter(|i| {
                only.is_none_or(|(inst, _)| {
                    program.parts[*i]
                        .instrument
                        .as_ref()
                        .is_some_and(|(li, _)| li == inst)
                })
            })
            .collect();
        if let Some((inst, ispan)) = only
            && layers.is_empty()
        {
            return Err(self.err(ispan, format!("`{name}` no tiene una capa con `@{inst}`")));
        }
        let mut out = Pattern::default();
        for idx in layers {
            let layer = &program.parts[idx];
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
            let mut inner = self.bind(m, &layer.params, values.clone(), depth, env);
            let mut acc = Pattern::default();
            self.exec(&layer.body, &mut inner, Mode::Part, &mut acc)?;
            let inst = layer.instrument.as_ref().map(|(i, _)| {
                self.instruments
                    .binary_search(&i.as_str())
                    .expect("validado al definir")
            });
            let acc = acc.map(|e| match inst {
                // `part x = ...` reemplaza el instrumento; una parte normal solo llena el que falta.
                Some(i) if layer.reassign => e.inst = Some(i),
                Some(i) => e.inst = e.inst.or(Some(i)),
                None if e.inst.is_none() => e.owner = e.owner.or(Some((m, idx))),
                None => {}
            });
            out.push_at(0.0, acc);
            self.check_size(out.events.len(), out.length, span)?;
        }
        Ok(out)
    }
}

/// Argumentos posicionales con su posición, y `vel` si vino.
type EventArgs = (Vec<(f64, Span)>, Option<f64>);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest;
    use crate::parser::parse_program;

    const TOML: &str = "[project]\nbpm = 120\n[instruments.guitar]\ncolor = \"#E4572E\"\nwave = \"sin(x)\"\n[instruments.piano]\ncolor = \"#F3C969\"\nwave = \"sin(x)\"\n[instruments.kick]\ncolor = \"#2E86AB\"\nsample = \"k.wav\"\n";

    fn run(src: &str) -> Result<Score, Diagnostic> {
        let m = manifest::parse("quetz.toml", TOML).unwrap();
        evaluate("t.qtz", src, &parse_program("t.qtz", src)?, &m, 0)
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

    fn midis(src: &str) -> Vec<i32> {
        times(src).into_iter().map(|(_, m)| m).collect()
    }

    fn err(src: &str) -> String {
        run(src).unwrap_err().message
    }

    /// Corre `f` con la pila que pide `lib.rs`: las pruebas de recursión profunda la necesitan.
    fn big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(crate::STACK_BYTES)
            .spawn(f)
            .unwrap()
            .join()
            .unwrap()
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
        // Una parte decorada dentro de otra conserva su propio instrumento.
        let s = run("@guitar part g { do(100) }\n@piano part r { g re(1) }\nplay r").unwrap();
        let i: Vec<_> = s.events.iter().map(|e| e.instrument.as_str()).collect();
        assert_eq!(i, vec!["guitar", "piano"]);
    }

    #[test]
    fn parte_sin_instrumento_es_error() {
        let e = run("part subida { do(200) }\nplay subida").unwrap_err();
        assert!(
            e.message.contains("`subida` no tiene instrumento"),
            "{}",
            e.message
        );
        assert_eq!((e.line, e.col), (1, 6));
        assert!(err("play do(1)").contains("esta nota no tiene instrumento"));
    }

    #[test]
    fn variables_y_globales() {
        let src = "val base = 250\nval motivo = la(base * 2)\n@guitar part m { val x = 2 var n = 1 n = n + x do(base).up(n) motivo }\nplay m";
        let s = run(src).unwrap();
        let t: Vec<_> = s
            .events
            .iter()
            .map(|e| (e.start_ms, e.midi, e.dur_ms))
            .collect();
        assert_eq!(t, vec![(0.0, 63, 250.0), (250.0, 69, 500.0)]);
        assert!(err("@guitar part m { val x = 1 x = 2 }\nplay m").contains("es `val`"));
        assert!(err("val b = 1\n@guitar part m { b = 2 }\nplay m").contains("global"));
        assert!(err("@guitar part m { y = 2 }\nplay m").contains("no está definido"));
        assert!(err("@guitar part m { val x = 1 val x = 2 }\nplay m").contains("ya está definido"));
        assert!(err("@guitar part m { val m = 1 }\nplay m").contains("ya es una parte"));
    }

    #[test]
    fn if_y_for() {
        let src = "@guitar part m(n) { if (n > 2 && n != 5) { do(1) } else if (n == 5) { re(1) } else { mi(1) } }\n@piano part p { m(3) m(5) m(0) }\nplay p";
        assert_eq!(midis(src), vec![60, 62, 64]);
        assert_eq!(
            midis("@guitar part m { for (i in 0..4) { do(100).up(i * 2) } }\nplay m"),
            vec![60, 62, 64, 66]
        );
        assert_eq!(
            midis("@guitar part m { for (p in [do, mi, sol + 12]) { p(100) } }\nplay m"),
            vec![60, 64, 79]
        );
        assert!(err("@guitar part m { if (1) { do(1) } }\nplay m").contains("verdadera o falsa"));
        assert!(
            err("@guitar part m { for (i in 3) { do(1) } }\nplay m").contains("recorre una lista")
        );
    }

    #[test]
    fn funciones_y_recursion() {
        let src = "fn fib(n) { if (n < 2) { return n } return fib(n - 1) + fib(n - 2) }\n@guitar part m { nota(fib(10) + 5, 100) }\nplay m";
        assert_eq!(midis(src), vec![60]);
        let src = "fn arpegio(base) { return base(100) >> (base + 4)(100) >> (base + 7)(100) }\n@guitar part m { arpegio(re) }\nplay m";
        assert_eq!(midis(src), vec![62, 66, 69]);
        assert!(
            err("fn f(x) { return x }\n@guitar part m { do(f(1, 2)) }\nplay m")
                .contains("1 argumento")
        );
        assert!(
            err("fn f() { val x = 1 }\n@guitar part m { do(f()) }\nplay m")
                .contains("sin `return`")
        );
        assert!(err("fn f() { do(1) }\n@guitar part m { f() }\nplay m").contains("no toca notas"));
        assert!(err("@guitar part m { return 1 }\nplay m").contains("solo va dentro"));
        assert!(err("fn m() { return 1 }\n@guitar part m { do(1) }").contains("ya hay una parte"));
    }

    #[test]
    fn listas_textos_y_alturas() {
        let src = "val escala = [do, re, mi] + [fa]\n@guitar part m { escala[len(escala) - 1](100) escala(200) }\nplay m";
        assert_eq!(
            times(src),
            vec![
                (0.0, 65),
                (100.0, 60),
                (100.0, 62),
                (100.0, 64),
                (100.0, 65)
            ]
        );
        assert_eq!(
            midis(
                "@guitar part m { if (\"a\" + \"b\" == \"ab\" && mi - do == 4) { do(1) } }\nplay m"
            ),
            vec![60]
        );
        assert!(err("@guitar part m { [1, 2][5](1) }\nplay m").contains("fuera de la lista"));
        assert!(err("@guitar part m { [1, 2](100) }\nplay m").contains("lleva alturas"));
        assert!(
            err("@guitar part m { if (do == 1) { do(1) } }\nplay m")
                .contains("no se puede comparar")
        );
        assert!(err("@guitar part m { do }\nplay m").contains("dale duración"));
    }

    #[test]
    fn azar_con_semilla() {
        let src =
            "@guitar part m { for (i in 0..8) { nota(60 + floor(rand(i) * 12), 100) } }\nplay m";
        let m = manifest::parse("quetz.toml", TOML).unwrap();
        let prog = parse_program("t", src).unwrap();
        let a = evaluate("t", src, &prog, &m, 0).unwrap();
        assert_eq!(a, evaluate("t", src, &prog, &m, 0).unwrap());
        assert_ne!(a.events, evaluate("t", src, &prog, &m, 1).unwrap().events);
    }

    #[test]
    fn limites() {
        assert!(err("@guitar part r { repeat(2000000) { do(1) } }\nplay r").contains("eventos"));
        assert!(err("@guitar part r { repeat(1000) { do(10s) } }\nplay r").contains("1 hora"));
        assert!(err("@guitar part r { for (i in 0..2000000) { } }\nplay r").contains("elementos"));
        assert!(
            err("@guitar part r { for (i in 0..2000) { for (j in 0..5000) { } } }\nplay r")
                .contains("pasos")
        );
        assert!(err("@guitar part r { do(1).up(5000) }\nplay r").contains("entero"));
        assert!(err("@guitar part r { la9(1) }\nplay r").contains("fuera de 0 a 127"));
        let recursion =
            big_stack(|| err("fn f(x) { return f(x) }\n@guitar part r { do(f(1)) }\nplay r"));
        assert!(recursion.contains("llamadas anidadas"), "{recursion}");
        let partes = big_stack(|| err("@guitar part r { r }\nplay r"));
        assert!(partes.contains("llamadas anidadas"), "{partes}");
    }

    #[test]
    fn errores_de_uso() {
        assert!(
            err("@guitar part r { do(1) }\n@guitar part r { re(1) }").contains("mismo instrumento")
        );
        assert!(err("@violin part r { do(1) }").contains("no está en quetz.toml"));
        assert!(err("@guitar part r { do(1, vel: 2) }\nplay r").contains("de 0 a 1"));
        // El evaluador acepta samples; cargarlos es de `compile_project` (pruebas en lib.rs).
        assert!(run("@kick part r { do(1) }\nplay r").is_ok());
        assert!(err("play nada").contains("no está definido"));
        assert!(err("@guitar part r { 3 }\nplay r").contains("no un número"));
        assert!(err("@guitar part r { do(1) >> 2 }\nplay r").contains("unen patrones"));
        assert!(err("@guitar part r { do(1).up(0.5) }\nplay r").contains("entero"));
        assert!(err("@guitar part r { do(1).tempo(2) }\nplay r").contains("no tienen `.tempo`"));
        assert!(err("@guitar part r { repeat(2.5) { do(1) } }\nplay r").contains("entero"));
        assert!(err("@guitar part r { every(0, 1s) { do(1) } }\nplay r").contains("mayor que 0"));
        assert!(err("@guitar part r { nota(200, 1) }\nplay r").contains("127"));
        assert!(err("@guitar part sin { do(1) }").contains("función"));
        assert!(err("@guitar part every { do(1) }").contains("reservada"));
        assert!(err("@guitar part r { _(1, vel: 0.5) }\nplay r").contains("silencio"));
    }

    #[test]
    fn sin_play_no_suena() {
        assert!(run("@guitar part r { do(1) }").unwrap().events.is_empty());
    }
}
