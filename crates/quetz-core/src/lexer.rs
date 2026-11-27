use crate::diag::{Diagnostic, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    /// Número con su unidad pegada (`500ms`, `10s`, `2b`), si la trae. Una fracción pegada
    /// (`1/8`) llega con unidad `/` y su valor ya dividido.
    Num(f64, Option<String>),
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Semi,
    /// `@` con espacio antes: decorador.
    At,
    /// `@` pegado a lo anterior (`riff@piano`): selección de capa.
    AtGlued,
    Dot,
    Shr,
    Amp,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Eof,
}

pub fn lex(file: &str, src: &str) -> Result<Vec<(Tok, Span)>, Diagnostic> {
    let bytes = src.as_bytes();
    let mut toks = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        let start = i;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if src[i..].starts_with("//") {
            i = src[i..].find('\n').map_or(bytes.len(), |n| i + n);
            continue;
        }
        let tok = if c.is_ascii_digit() {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            let value: f64 = src[start..i].parse().expect("solo dígitos y un punto");
            let int_part = !src[start..i].contains('.');
            if int_part && i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1].is_ascii_digit()
            {
                let den_start = i + 1;
                i = den_start;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                let den: f64 = src[den_start..i].parse().expect("solo dígitos");
                if den == 0.0 {
                    return Err(Diagnostic::new(
                        file,
                        src,
                        Span::new(start, i),
                        "fracción con denominador 0",
                    ));
                }
                toks.push((Tok::Num(value / den, Some("/".into())), Span::new(start, i)));
                continue;
            }
            let unit_start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let unit = (i > unit_start).then(|| src[unit_start..i].to_string());
            Tok::Num(value, unit)
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            // El sostenido solo existe en notas (`do#5`); el parser valida que lo sea.
            if i < bytes.len() && bytes[i] == b'#' {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
            }
            Tok::Ident(src[start..i].to_string())
        } else {
            i += 1;
            match c {
                b'(' => Tok::LParen,
                b')' => Tok::RParen,
                b'{' => Tok::LBrace,
                b'}' => Tok::RBrace,
                b',' => Tok::Comma,
                b':' => Tok::Colon,
                b';' => Tok::Semi,
                b'@' if start > 0 && !bytes[start - 1].is_ascii_whitespace() => Tok::AtGlued,
                b'@' => Tok::At,
                b'[' => Tok::LBracket,
                b']' => Tok::RBracket,
                b'.' => Tok::Dot,
                b'&' => Tok::Amp,
                b'>' if bytes.get(i) == Some(&b'>') => {
                    i += 1;
                    Tok::Shr
                }
                b'+' => Tok::Plus,
                b'-' => Tok::Minus,
                b'*' => Tok::Star,
                b'/' => Tok::Slash,
                b'%' => Tok::Percent,
                _ => {
                    let ch = src[start..].chars().next().unwrap();
                    let span = Span::new(start, start + ch.len_utf8());
                    return Err(Diagnostic::new(
                        file,
                        src,
                        span,
                        format!("carácter inesperado `{ch}`"),
                    ));
                }
            }
        };
        toks.push((tok, Span::new(start, i)));
    }
    toks.push((Tok::Eof, Span::new(src.len(), src.len())));
    Ok(toks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<Tok> {
        lex("t", src).unwrap().into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn numeros_unidades_y_notas() {
        assert_eq!(
            kinds("do#5(10s) // nada\n0.4"),
            vec![
                Tok::Ident("do#5".into()),
                Tok::LParen,
                Tok::Num(10.0, Some("s".into())),
                Tok::RParen,
                Tok::Num(0.4, None),
                Tok::Eof
            ]
        );
    }

    #[test]
    fn fracciones_operadores_y_arroba() {
        assert_eq!(
            kinds("1/8 1 / 8 a@b @c >> & . [ ]"),
            vec![
                Tok::Num(0.125, Some("/".into())),
                Tok::Num(1.0, None),
                Tok::Slash,
                Tok::Num(8.0, None),
                Tok::Ident("a".into()),
                Tok::AtGlued,
                Tok::Ident("b".into()),
                Tok::At,
                Tok::Ident("c".into()),
                Tok::Shr,
                Tok::Amp,
                Tok::Dot,
                Tok::LBracket,
                Tok::RBracket,
                Tok::Eof
            ]
        );
        assert!(lex("t", "1/0").is_err());
    }

    #[test]
    fn caracter_invalido_da_posicion() {
        let e = lex("t", "do(1)\n  $").unwrap_err();
        assert_eq!((e.line, e.col), (2, 3));
    }
}
