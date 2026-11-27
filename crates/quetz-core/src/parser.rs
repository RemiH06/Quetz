//! Parser descendente recursivo; las expresiones van por precedencia (Pratt).
//!
//! Precedencia, de menor a mayor: `>>`, `&`, `+ -`, `* / %`, `-` unario, y luego los sufijos
//! `.metodo(...)`, `.nota` y `@capa`.

use crate::diag::{Diagnostic, Span};
use crate::lexer::{Tok, lex};

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Num {
        value: f64,
        unit: Option<String>,
        span: Span,
    },
    Ident {
        name: String,
        span: Span,
    },
    Call {
        name: String,
        name_span: Span,
        args: Vec<Arg>,
        span: Span,
    },
    /// `[do mi sol](2000, vel: 0.6)`
    Chord {
        notes: Vec<(String, Span)>,
        args: Vec<Arg>,
        span: Span,
    },
    /// `repeat(4) { ... }`, `every(1000, 10s) { ... }`
    Block {
        name: String,
        name_span: Span,
        args: Vec<Arg>,
        body: Vec<Expr>,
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
    Neg {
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
    pub body: Vec<Expr>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub parts: Vec<Part>,
    pub plays: Vec<Expr>,
}

impl Expr {
    pub fn span(&self) -> Span {
        match self {
            Expr::Num { span, .. }
            | Expr::Ident { span, .. }
            | Expr::Call { span, .. }
            | Expr::Chord { span, .. }
            | Expr::Block { span, .. }
            | Expr::Method { span, .. }
            | Expr::Layer { span, .. }
            | Expr::Neg { span, .. }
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
    let mut p = Parser {
        file,
        src,
        toks: lex(file, src)?,
        pos: 0,
    };
    let mut prog = Program::default();
    loop {
        match p.peek().clone() {
            Tok::Eof => return Ok(prog),
            Tok::Semi => p.pos += 1,
            Tok::At | Tok::AtGlued => {
                p.pos += 1;
                let inst = p.ident("el nombre del instrumento después de `@`")?;
                if !matches!(p.peek(), Tok::Ident(k) if k == "part") {
                    return Err(p.error("esperaba `part` después del decorador"));
                }
                p.pos += 1;
                prog.parts.push(p.part(Some(inst))?);
            }
            Tok::Ident(k) if k == "part" => {
                p.pos += 1;
                prog.parts.push(p.part(None)?);
            }
            Tok::Ident(k) if k == "play" => {
                p.pos += 1;
                prog.plays.push(p.expr(0)?);
            }
            _ => return Err(p.error("esperaba `part`, `play` o `@instrumento`")),
        }
    }
}

/// Parsea una expresión suelta, como la fórmula `wave` del manifiesto.
pub fn parse_expr(file: &str, src: &str) -> Result<Expr, Diagnostic> {
    let mut p = Parser {
        file,
        src,
        toks: lex(file, src)?,
        pos: 0,
    };
    let e = p.expr(0)?;
    if *p.peek() != Tok::Eof {
        return Err(p.error("sobra texto después de la expresión"));
    }
    Ok(e)
}

impl Parser<'_> {
    fn peek(&self) -> &Tok {
        &self.toks[self.pos].0
    }

    fn span(&self) -> Span {
        self.toks[self.pos].1
    }

    fn prev_span(&self) -> Span {
        self.toks[self.pos - 1].1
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

    fn part(&mut self, instrument: Option<(String, Span)>) -> Result<Part, Diagnostic> {
        let (name, name_span) = self.ident("el nombre de la parte")?;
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
        let body = self.block("la parte")?;
        Ok(Part {
            name,
            name_span,
            instrument,
            params,
            body,
        })
    }

    /// `{ expr expr ... }`; los `;` son opcionales.
    fn block(&mut self, what: &str) -> Result<Vec<Expr>, Diagnostic> {
        self.expect(Tok::LBrace, &format!("`{{` para abrir {what}"))?;
        let mut body = Vec::new();
        loop {
            match self.peek() {
                Tok::RBrace => break,
                Tok::Semi => self.pos += 1,
                Tok::Eof => return Err(self.error(&format!("falta `}}` para cerrar {what}"))),
                _ => body.push(self.expr(0)?),
            }
        }
        self.pos += 1;
        Ok(body)
    }

    fn expr(&mut self, min_bp: u8) -> Result<Expr, Diagnostic> {
        let mut left = self.prefix()?;
        loop {
            let (op, bp) = match self.peek() {
                Tok::Shr => (BinOp::Seq, 2),
                Tok::Amp => (BinOp::Par, 4),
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
            Tok::Minus => {
                self.pos += 1;
                let expr = self.expr(30)?;
                let span = span.to(expr.span());
                return Ok(Expr::Neg {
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
                let mut notes = Vec::new();
                while *self.peek() != Tok::RBracket {
                    notes.push(self.ident("una nota del acorde o `]`")?);
                }
                self.pos += 1;
                self.expect(Tok::LParen, "`(` con la duración del acorde")?;
                let args = self.args()?;
                Expr::Chord {
                    notes,
                    args,
                    span: span.to(self.prev_span()),
                }
            }
            Tok::Ident(name) => {
                self.pos += 1;
                if *self.peek() != Tok::LParen {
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
        let Expr::Call { args, .. } = &p.parts[0].body[2] else {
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
    fn acordes_bloques_capas_y_parametros() {
        let p = parse_program(
            "t",
            "part s(n, m) { [do mi sol](2000, vel: 0.6) every(1000, 10s) { do(500) } sing(500).re }\nplay riff@piano\n@guitar part x { do(1) }",
        )
        .unwrap();
        assert_eq!(p.parts[0].params.len(), 2);
        let body = &p.parts[0].body;
        assert!(matches!(&body[0], Expr::Chord { notes, .. } if notes.len() == 3));
        assert!(
            matches!(&body[1], Expr::Block { name, body, .. } if name == "every" && body.len() == 1)
        );
        assert!(matches!(&body[2], Expr::Method { args: None, .. }));
        assert!(matches!(&p.plays[0], Expr::Layer { instrument, .. } if instrument == "piano"));
        // El `@guitar` de la línea siguiente es decorador, no capa de `riff`.
        assert_eq!(p.parts.len(), 2);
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
    }
}
