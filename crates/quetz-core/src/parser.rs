//! Parser descendente recursivo; las expresiones van por precedencia (Pratt).
//!
//! Precedencia, de menor a mayor: `||`, `&&`, comparaciones, `>>`, `&`, `..`, `+ -`, `* / %`,
//! unarios (`-`, `!`) y los sufijos `.metodo(...)`, `@capa`, `[i]` y `(...)` pegados.

use crate::diag::{Diagnostic, Span};
use crate::lexer::{Tok, lex};

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num {
        value: f64,
        unit: Option<String>,
        span: Span,
    },
    Bool {
        value: bool,
        span: Span,
    },
    Text {
        value: String,
        span: Span,
    },
    Ident {
        name: String,
        span: Span,
    },
    /// `nombre(args)`: nota, silencio, parte, `fn`, función matemática o variable llamable.
    Call {
        name: String,
        name_span: Span,
        args: Vec<Arg>,
        span: Span,
    },
    /// `[do mi sol]`, `[1, 2, 3]`
    List {
        items: Vec<Expr>,
        span: Span,
    },
    /// Llamada sobre un valor: `[do mi sol](2000)`, `escala[0](500)`.
    Apply {
        target: Box<Expr>,
        args: Vec<Arg>,
        span: Span,
    },
    /// `xs[i]`
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
        span: Span,
    },
    /// `repeat(4) { ... }`, `every(1000, 10s) { ... }`
    Block {
        name: String,
        name_span: Span,
        args: Vec<Arg>,
        body: Vec<Stmt>,
        span: Span,
    },
    /// `a.up(3)`; sin paréntesis (`sing(500).do`), `args` es `None`.
    Method {
        target: Box<Expr>,
        name: String,
        name_span: Span,
        args: Option<Vec<Arg>>,
        span: Span,
    },
    /// `riff@piano`
    Layer {
        target: Box<Expr>,
        instrument: String,
        instrument_span: Span,
        span: Span,
    },
    Unary {
        op: UnOp,
        expr: Box<Expr>,
        span: Span,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
        span: Span,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    /// `>>`: secuencia.
    Seq,
    /// `&`: simultáneo.
    Par,
    /// `a..b`: lista de enteros de `a` a `b - 1`.
    Range,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    /// `val x = ...` (`mutable: false`) o `var x = ...`.
    Let {
        name: String,
        name_span: Span,
        mutable: bool,
        value: Expr,
    },
    Assign {
        name: String,
        name_span: Span,
        value: Expr,
    },
    If {
        cond: Expr,
        then: Vec<Stmt>,
        otherwise: Vec<Stmt>,
    },
    For {
        var: String,
        var_span: Span,
        iter: Expr,
        body: Vec<Stmt>,
    },
    Return {
        value: Expr,
        span: Span,
    },
    Expr(Expr),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    pub name: Option<(String, Span)>,
    pub value: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub name_span: Span,
    pub instrument: Option<(String, Span)>,
    pub params: Vec<(String, Span)>,
    pub body: Vec<Stmt>,
    /// `part riff = expr`: el decorador reemplaza el instrumento de todo lo que suena, aunque
    /// ya tuviera uno (§9: se conservan los tiempos, cambia el timbre).
    pub reassign: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Import {
    /// Nombre del módulo sin `.qtz`, relativo a la carpeta del archivo que importa.
    pub module: String,
    pub alias: String,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Func {
    pub name: String,
    pub name_span: Span,
    pub params: Vec<(String, Span)>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub imports: Vec<Import>,
    pub parts: Vec<Part>,
    pub fns: Vec<Func>,
    /// `val` del nivel superior, en orden; se evalúan antes que los `play`.
    pub globals: Vec<Stmt>,
    pub plays: Vec<Expr>,
}

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Expr::Num { span, .. }
            | Expr::Bool { span, .. }
            | Expr::Text { span, .. }
            | Expr::Ident { span, .. }
            | Expr::Call { span, .. }
            | Expr::List { span, .. }
            | Expr::Apply { span, .. }
            | Expr::Index { span, .. }
            | Expr::Block { span, .. }
            | Expr::Method { span, .. }
            | Expr::Layer { span, .. }
            | Expr::Unary { span, .. }
            | Expr::Binary { span, .. } => *span,
        }
    }
}

struct Parser<'a> {
    file: &'a str,
    src: &'a str,
    toks: Vec<(Tok, Span)>,
    pos: usize,
}

pub fn parse_program(file: &str, src: &str) -> Result<Program, Diagnostic> {
    parse_module(file, src, 0)
}

/// Parsea el módulo número `id` de un proyecto; sus rangos llevan ese número.
pub fn parse_module(file: &str, src: &str, id: usize) -> Result<Program, Diagnostic> {
    let mut p = Parser::new(file, src, id)?;
    let mut prog = Program::default();
    loop {
        match p.peek().clone() {
            Tok::Eof => return Ok(prog),
            Tok::Semi => p.pos += 1,
            Tok::At | Tok::AtGlued => {
                p.pos += 1;
                let inst = p.ident("el nombre del instrumento después de `@`")?;
                if !p.at_keyword("part") {
                    return Err(p.error("esperaba `part` después del decorador"));
                }
                p.pos += 1;
                prog.parts.push(p.part(Some(inst))?);
            }
            Tok::Ident(k) => match k.as_str() {
                "part" => {
                    p.pos += 1;
                    prog.parts.push(p.part(None)?);
                }
                "play" => {
                    p.pos += 1;
                    prog.plays.push(p.expr(0)?);
                }
                "fn" => {
                    p.pos += 1;
                    let (name, name_span) = p.ident("el nombre de la función")?;
                    let params = p.params()?;
                    let body = p.block("la función")?;
                    prog.fns.push(Func {
                        name,
                        name_span,
                        params,
                        body,
                    });
                }
                "val" => prog.globals.push(p.stmt()?),
                "import" => {
                    let start = p.span();
                    p.pos += 1;
                    let (module, _) =
                        p.ident("el nombre del módulo, como `import samples as samp`")?;
                    // La extensión es opcional: `import samples.qtz as samp`.
                    if *p.peek() == Tok::Dot
                        && matches!(&p.toks[p.pos + 1].0, Tok::Ident(e) if e == "qtz")
                    {
                        p.pos += 2;
                    }
                    let alias = if p.at_keyword("as") {
                        p.pos += 1;
                        p.ident("el alias después de `as`")?.0
                    } else {
                        module.clone()
                    };
                    let span = start.to(p.prev_span());
                    prog.imports.push(Import {
                        module,
                        alias,
                        span,
                    });
                }
                "var" => {
                    return Err(p.error(
                        "en el nivel superior solo va `val`; `var` va dentro de partes y funciones",
                    ));
                }
                _ => {
                    return Err(
                        p.error("esperaba `part`, `play`, `fn`, `val`, `import` o `@instrumento`")
                    );
                }
            },
            _ => {
                return Err(
                    p.error("esperaba `part`, `play`, `fn`, `val`, `import` o `@instrumento`")
                );
            }
        }
    }
}

/// Parsea una expresión suelta, como la fórmula `wave` del manifiesto.
pub fn parse_expr(file: &str, src: &str) -> Result<Expr, Diagnostic> {
    let mut p = Parser::new(file, src, 0)?;
    let e = p.expr(0)?;
    if *p.peek() != Tok::Eof {
        return Err(p.error("sobra texto después de la expresión"));
    }
    Ok(e)
}

impl<'a> Parser<'a> {
    fn new(file: &'a str, src: &'a str, id: usize) -> Result<Self, Diagnostic> {
        Ok(Parser {
            file,
            src,
            toks: lex(file, src)?
                .into_iter()
                .map(|(t, s)| (t, s.in_file(id)))
                .collect(),
            pos: 0,
        })
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.pos].0
    }

    fn span(&self) -> Span {
        self.toks[self.pos].1
    }

    fn prev_span(&self) -> Span {
        self.toks[self.pos - 1].1
    }

    /// El token actual va pegado al anterior, sin espacio (`xs[0]`, `[do mi](500)`).
    fn glued(&self) -> bool {
        self.pos > 0 && self.toks[self.pos].1.start == self.toks[self.pos - 1].1.end
    }

    fn at_keyword(&self, k: &str) -> bool {
        matches!(self.peek(), Tok::Ident(name) if name == k)
    }

    fn error(&self, msg: &str) -> Diagnostic {
        Diagnostic::new(self.file, self.src, self.span(), msg)
    }

    fn expect(&mut self, tok: Tok, what: &str) -> Result<(), Diagnostic> {
        if *self.peek() == tok {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(&format!("esperaba {what}")))
        }
    }

    fn ident(&mut self, what: &str) -> Result<(String, Span), Diagnostic> {
        match self.peek().clone() {
            Tok::Ident(name) => {
                self.pos += 1;
                Ok((name, self.prev_span()))
            }
            _ => Err(self.error(&format!("esperaba {what}"))),
        }
    }

    /// `(a, b)` opcional después del nombre de una parte o función.
    fn params(&mut self) -> Result<Vec<(String, Span)>, Diagnostic> {
        let mut params = Vec::new();
        if *self.peek() == Tok::LParen {
            self.pos += 1;
            while *self.peek() != Tok::RParen {
                params.push(self.ident("el nombre de un parámetro")?);
                if *self.peek() != Tok::Comma {
                    break;
                }
                self.pos += 1;
            }
            self.expect(Tok::RParen, "`)` o `,`")?;
        }
        Ok(params)
    }

    fn part(&mut self, instrument: Option<(String, Span)>) -> Result<Part, Diagnostic> {
        let (name, name_span) = self.ident("el nombre de la parte")?;
        let params = self.params()?;
        let reassign = *self.peek() == Tok::Assign;
        let body = if reassign {
            self.pos += 1;
            vec![Stmt::Expr(self.expr(0)?)]
        } else {
            self.block("la parte")?
        };
        Ok(Part {
            name,
            name_span,
            instrument,
            params,
            body,
            reassign,
        })
    }

    /// `{ sentencia sentencia ... }`; los `;` son opcionales.
    fn block(&mut self, what: &str) -> Result<Vec<Stmt>, Diagnostic> {
        self.expect(Tok::LBrace, &format!("`{{` para abrir {what}"))?;
        let mut body = Vec::new();
        loop {
            match self.peek() {
                Tok::RBrace => break,
                Tok::Semi => self.pos += 1,
                Tok::Eof => return Err(self.error(&format!("falta `}}` para cerrar {what}"))),
                _ => body.push(self.stmt()?),
            }
        }
        self.pos += 1;
        Ok(body)
    }

    fn stmt(&mut self) -> Result<Stmt, Diagnostic> {
        let Tok::Ident(k) = self.peek().clone() else {
            return Ok(Stmt::Expr(self.expr(0)?));
        };
        match k.as_str() {
            "val" | "var" => {
                self.pos += 1;
                let (name, name_span) = self.ident("el nombre de la variable")?;
                self.expect(Tok::Assign, "`=`")?;
                Ok(Stmt::Let {
                    name,
                    name_span,
                    mutable: k == "var",
                    value: self.expr(0)?,
                })
            }
            "if" => {
                self.pos += 1;
                self.expect(Tok::LParen, "`(` con la condición")?;
                let cond = self.expr(0)?;
                self.expect(Tok::RParen, "`)` después de la condición")?;
                let then = self.block("el `if`")?;
                let otherwise = if self.at_keyword("else") {
                    self.pos += 1;
                    if self.at_keyword("if") {
                        vec![self.stmt()?]
                    } else {
                        self.block("el `else`")?
                    }
                } else {
                    Vec::new()
                };
                Ok(Stmt::If {
                    cond,
                    then,
                    otherwise,
                })
            }
            "for" => {
                self.pos += 1;
                self.expect(Tok::LParen, "`(` después de `for`")?;
                let (var, var_span) = self.ident("la variable del `for`")?;
                if !self.at_keyword("in") {
                    return Err(self.error("esperaba `in`, como en `for (i in 0..4)`"));
                }
                self.pos += 1;
                let iter = self.expr(0)?;
                self.expect(Tok::RParen, "`)` después de la lista del `for`")?;
                let body = self.block("el `for`")?;
                Ok(Stmt::For {
                    var,
                    var_span,
                    iter,
                    body,
                })
            }
            "return" => {
                let span = self.span();
                self.pos += 1;
                Ok(Stmt::Return {
                    value: self.expr(0)?,
                    span,
                })
            }
            "part" | "play" | "fn" | "import" => {
                Err(self.error(&format!("`{k}` solo va en el nivel superior")))
            }
            _ if self.toks[self.pos + 1].0 == Tok::Assign => {
                let (name, name_span) = self.ident("una variable")?;
                self.pos += 1;
                Ok(Stmt::Assign {
                    name,
                    name_span,
                    value: self.expr(0)?,
                })
            }
            _ => Ok(Stmt::Expr(self.expr(0)?)),
        }
    }

    fn expr(&mut self, min_bp: u8) -> Result<Expr, Diagnostic> {
        let mut left = self.prefix()?;
        loop {
            let (op, bp) = match self.peek() {
                Tok::OrOr => (BinOp::Or, 1),
                Tok::AndAnd => (BinOp::And, 2),
                Tok::Eq => (BinOp::Eq, 3),
                Tok::Ne => (BinOp::Ne, 3),
                Tok::Lt => (BinOp::Lt, 3),
                Tok::Le => (BinOp::Le, 3),
                Tok::Gt => (BinOp::Gt, 3),
                Tok::Ge => (BinOp::Ge, 3),
                Tok::Shr => (BinOp::Seq, 4),
                Tok::Amp => (BinOp::Par, 5),
                Tok::DotDot => (BinOp::Range, 7),
                Tok::Plus => (BinOp::Add, 10),
                Tok::Minus => (BinOp::Sub, 10),
                Tok::Star => (BinOp::Mul, 20),
                Tok::Slash => (BinOp::Div, 20),
                Tok::Percent => (BinOp::Rem, 20),
                _ => return Ok(left),
            };
            if bp <= min_bp {
                return Ok(left);
            }
            self.pos += 1;
            let right = self.expr(bp)?;
            let span = left.span().to(right.span());
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
                span,
            };
        }
    }

    fn prefix(&mut self) -> Result<Expr, Diagnostic> {
        let span = self.span();
        let atom = match self.peek().clone() {
            Tok::Num(value, unit) => {
                self.pos += 1;
                Expr::Num { value, unit, span }
            }
            Tok::Str(value) => {
                self.pos += 1;
                Expr::Text { value, span }
            }
            Tok::Minus | Tok::Bang => {
                let op = if *self.peek() == Tok::Minus {
                    UnOp::Neg
                } else {
                    UnOp::Not
                };
                self.pos += 1;
                let expr = self.expr(30)?;
                let span = span.to(expr.span());
                return Ok(Expr::Unary {
                    op,
                    expr: Box::new(expr),
                    span,
                });
            }
            Tok::LParen => {
                self.pos += 1;
                let e = self.expr(0)?;
                self.expect(Tok::RParen, "`)`")?;
                e
            }
            Tok::LBracket => {
                self.pos += 1;
                let mut items = Vec::new();
                while *self.peek() != Tok::RBracket {
                    if *self.peek() == Tok::Eof {
                        return Err(self.error("falta `]` para cerrar la lista"));
                    }
                    items.push(self.expr(0)?);
                    if *self.peek() == Tok::Comma {
                        self.pos += 1;
                    }
                }
                self.pos += 1;
                Expr::List {
                    items,
                    span: span.to(self.prev_span()),
                }
            }
            Tok::Ident(name) if name == "true" || name == "false" => {
                self.pos += 1;
                Expr::Bool {
                    value: name == "true",
                    span,
                }
            }
            Tok::Ident(name) => {
                self.pos += 1;
                // Llamada solo con `(` pegado: `riff (a >> b)` son dos sentencias.
                if !(*self.peek() == Tok::LParen && self.glued()) {
                    Expr::Ident { name, span }
                } else {
                    self.pos += 1;
                    let args = self.args()?;
                    if *self.peek() == Tok::LBrace {
                        let body = self.block(&format!("`{name}`"))?;
                        Expr::Block {
                            name,
                            name_span: span,
                            args,
                            body,
                            span: span.to(self.prev_span()),
                        }
                    } else {
                        Expr::Call {
                            name,
                            name_span: span,
                            args,
                            span: span.to(self.prev_span()),
                        }
                    }
                }
            }
            _ => return Err(self.error("esperaba una expresión")),
        };
        self.postfix(atom)
    }

    fn postfix(&mut self, mut e: Expr) -> Result<Expr, Diagnostic> {
        loop {
            match self.peek() {
                Tok::Dot => {
                    self.pos += 1;
                    let (name, name_span) = self.ident("un método después de `.`")?;
                    let args = if *self.peek() == Tok::LParen {
                        self.pos += 1;
                        Some(self.args()?)
                    } else {
                        None
                    };
                    let span = e.span().to(self.prev_span());
                    e = Expr::Method {
                        target: Box::new(e),
                        name,
                        name_span,
                        args,
                        span,
                    };
                }
                Tok::AtGlued => {
                    self.pos += 1;
                    let (instrument, instrument_span) =
                        self.ident("un instrumento después de `@`")?;
                    let span = e.span().to(instrument_span);
                    e = Expr::Layer {
                        target: Box::new(e),
                        instrument,
                        instrument_span,
                        span,
                    };
                }
                Tok::LBracket if self.glued() => {
                    self.pos += 1;
                    let index = self.expr(0)?;
                    self.expect(Tok::RBracket, "`]`")?;
                    let span = e.span().to(self.prev_span());
                    e = Expr::Index {
                        target: Box::new(e),
                        index: Box::new(index),
                        span,
                    };
                }
                Tok::LParen if self.glued() => {
                    self.pos += 1;
                    let args = self.args()?;
                    let span = e.span().to(self.prev_span());
                    e = Expr::Apply {
                        target: Box::new(e),
                        args,
                        span,
                    };
                }
                _ => return Ok(e),
            }
        }
    }

    /// Argumentos después de `(`, hasta `)` inclusive. Los nombrados van al final: `vel: 0.6`.
    fn args(&mut self) -> Result<Vec<Arg>, Diagnostic> {
        let mut args = Vec::new();
        while *self.peek() != Tok::RParen {
            let named =
                matches!(self.peek(), Tok::Ident(_)) && self.toks[self.pos + 1].0 == Tok::Colon;
            let name = if named {
                let n = self.ident("un nombre")?;
                self.pos += 1;
                Some(n)
            } else {
                None
            };
            args.push(Arg {
                name,
                value: self.expr(0)?,
            });
            if *self.peek() != Tok::Comma {
                break;
            }
            self.pos += 1;
        }
        self.expect(Tok::RParen, "`)` o `,`")?;
        Ok(args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(src: &str) -> Vec<Stmt> {
        parse_program("t", &format!("part p {{ {src} }}"))
            .unwrap()
            .parts
            .remove(0)
            .body
    }

    #[test]
    fn parte_con_decorador_y_play() {
        let p = parse_program(
            "t",
            "@guitar\npart riff { do4(1000) _(1500); re4(500, vel: 0.6) }\nplay riff",
        )
        .unwrap();
        assert_eq!(p.parts.len(), 1);
        assert_eq!(p.parts[0].instrument.as_ref().unwrap().0, "guitar");
        assert_eq!(p.parts[0].body.len(), 3);
        let Stmt::Expr(Expr::Call { args, .. }) = &p.parts[0].body[2] else {
            panic!()
        };
        assert_eq!(args[1].name.as_ref().unwrap().0, "vel");
        assert!(matches!(&p.plays[0], Expr::Ident { name, .. } if name == "riff"));
    }

    #[test]
    fn precedencia() {
        let e = parse_expr("t", "1 + 2 * -3").unwrap();
        let Expr::Binary {
            op: BinOp::Add,
            right,
            ..
        } = e
        else {
            panic!()
        };
        assert!(matches!(*right, Expr::Binary { op: BinOp::Mul, .. }));
        let e = parse_expr("t", "a < 1 + 2 && !b || c == d").unwrap();
        assert!(matches!(e, Expr::Binary { op: BinOp::Or, .. }));
        let e = parse_expr("t", "0..n + 1").unwrap();
        assert!(matches!(
            e,
            Expr::Binary {
                op: BinOp::Range,
                ..
            }
        ));
    }

    #[test]
    fn algebra_de_patrones() {
        // (riff * 4) >> (a & b.up(3))
        let e = parse_expr("t", "riff * 4 >> a & b.up(3)").unwrap();
        let Expr::Binary {
            op: BinOp::Seq,
            left,
            right,
            ..
        } = e
        else {
            panic!()
        };
        assert!(matches!(*left, Expr::Binary { op: BinOp::Mul, .. }));
        let Expr::Binary {
            op: BinOp::Par,
            right: b,
            ..
        } = *right
        else {
            panic!()
        };
        assert!(matches!(*b, Expr::Method { ref name, .. } if name == "up"));
    }

    #[test]
    fn acordes_listas_e_indices() {
        let b = body("[do mi sol](2000, vel: 0.6) [do mi] (a >> b) xs[0](500) [1, -2]");
        assert!(
            matches!(&b[0], Stmt::Expr(Expr::Apply { target, .. }) if matches!(**target, Expr::List { ref items, .. } if items.len() == 3))
        );
        // Con espacio antes, `(` no aplica la lista: son dos sentencias.
        assert!(matches!(&b[1], Stmt::Expr(Expr::List { .. })));
        assert!(matches!(
            &b[2],
            Stmt::Expr(Expr::Binary { op: BinOp::Seq, .. })
        ));
        assert!(
            matches!(&b[3], Stmt::Expr(Expr::Apply { target, .. }) if matches!(**target, Expr::Index { .. }))
        );
        assert!(matches!(&b[4], Stmt::Expr(Expr::List { items, .. }) if items.len() == 2));
    }

    #[test]
    fn bloques_capas_y_parametros() {
        let p = parse_program(
            "t",
            "part s(n, m) { every(1000, 10s) { do(500) } sing(500).re }\nplay riff@piano\n@guitar part x { do(1) }",
        )
        .unwrap();
        assert_eq!(p.parts[0].params.len(), 2);
        let body = &p.parts[0].body;
        assert!(
            matches!(&body[0], Stmt::Expr(Expr::Block { name, body, .. }) if name == "every" && body.len() == 1)
        );
        assert!(matches!(
            &body[1],
            Stmt::Expr(Expr::Method { args: None, .. })
        ));
        assert!(matches!(&p.plays[0], Expr::Layer { instrument, .. } if instrument == "piano"));
        // El `@guitar` de la línea siguiente es decorador, no capa de `riff`.
        assert_eq!(p.parts.len(), 2);
    }

    #[test]
    fn sentencias() {
        let b = body(
            "val a = 1 var n = 2 n = n + 1 if (n > 2) { do(1) } else if (n < 0) { re(1) } else { mi(1) } for (i in 0..n) { do(i) }",
        );
        assert!(matches!(&b[0], Stmt::Let { mutable: false, .. }));
        assert!(matches!(&b[1], Stmt::Let { mutable: true, .. }));
        assert!(matches!(&b[2], Stmt::Assign { name, .. } if name == "n"));
        let Stmt::If { otherwise, .. } = &b[3] else {
            panic!()
        };
        assert!(matches!(&otherwise[0], Stmt::If { otherwise, .. } if otherwise.len() == 1));
        assert!(matches!(&b[4], Stmt::For { var, body, .. } if var == "i" && body.len() == 1));
    }

    #[test]
    fn nivel_superior() {
        let p = parse_program("t", "val base = 500\nfn doble(x) { return x * 2 }\nplay a").unwrap();
        assert_eq!((p.globals.len(), p.fns.len(), p.plays.len()), (1, 1, 1));
        assert!(
            parse_program("t", "var n = 1")
                .unwrap_err()
                .message
                .contains("solo va `val`")
        );
        assert!(
            parse_program("t", "part a { fn f() { return 1 } }")
                .unwrap_err()
                .message
                .contains("nivel superior")
        );
    }

    #[test]
    fn import_y_parte_reasignada() {
        let src =
            "import samples as samp\nimport extra.qtz\n@metal_drum\npart riff = samp.riff@bass";
        let p = parse_module("demo.qtz", src, 3).unwrap();
        let i: Vec<_> = p
            .imports
            .iter()
            .map(|i| (i.module.as_str(), i.alias.as_str()))
            .collect();
        assert_eq!(i, vec![("samples", "samp"), ("extra", "extra")]);
        assert!(p.parts[0].reassign);
        let Stmt::Expr(Expr::Layer { target, .. }) = &p.parts[0].body[0] else {
            panic!()
        };
        assert!(matches!(**target, Expr::Method { ref name, args: None, .. } if name == "riff"));
        assert_eq!(p.imports[0].span.file, 3);
    }

    #[test]
    fn error_de_sintaxis_con_posicion() {
        let e = parse_program("demo.qtz", "part riff {\n  do4(1000\n}").unwrap_err();
        assert_eq!((e.line, e.col), (3, 1));
        assert!(e.message.contains("`)`"));
    }

    #[test]
    fn parte_sin_cerrar() {
        let e = parse_program("t", "part riff { do(1)").unwrap_err();
        assert!(e.message.contains("falta `}`"));
        let e = parse_program("t", "part riff { [do mi").unwrap_err();
        assert!(e.message.contains("falta `]`"));
    }
}
