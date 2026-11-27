//! Parser descendente recursivo; las expresiones van por precedencia (Pratt).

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
            Tok::At => {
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
        self.expect(Tok::LBrace, "`{` para abrir la parte")?;
        let mut body = Vec::new();
        loop {
            match self.peek() {
                Tok::RBrace => break,
                Tok::Semi => self.pos += 1,
                Tok::Eof => return Err(self.error("falta `}` para cerrar la parte")),
                _ => body.push(self.expr(0)?),
            }
        }
        self.pos += 1;
        Ok(Part {
            name,
            name_span,
            instrument,
            body,
        })
    }

    fn expr(&mut self, min_bp: u8) -> Result<Expr, Diagnostic> {
        let mut left = self.prefix()?;
        loop {
            let (op, bp) = match self.peek() {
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
        match self.peek().clone() {
            Tok::Num(value, unit) => {
                self.pos += 1;
                Ok(Expr::Num { value, unit, span })
            }
            Tok::Minus => {
                self.pos += 1;
                let expr = self.expr(30)?;
                let span = span.to(expr.span());
                Ok(Expr::Neg {
                    expr: Box::new(expr),
                    span,
                })
            }
            Tok::LParen => {
                self.pos += 1;
                let e = self.expr(0)?;
                self.expect(Tok::RParen, "`)`")?;
                Ok(e)
            }
            Tok::Ident(name) => {
                self.pos += 1;
                if *self.peek() != Tok::LParen {
                    return Ok(Expr::Ident { name, span });
                }
                self.pos += 1;
                let args = self.args()?;
                Ok(Expr::Call {
                    name,
                    name_span: span,
                    args,
                    span: span.to(self.prev_span()),
                })
            }
            _ => Err(self.error("esperaba una expresión")),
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
