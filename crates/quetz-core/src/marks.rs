//! Dónde aparece cada instrumento en un `.qtz`, para que un editor lo pinte con su color.
//! Trabaja sobre tokens y no sobre el árbol: mientras se escribe, el archivo casi nunca parsea
//! completo, y el color no debe parpadear por un error a media parte.

use crate::diag::Span;
use crate::lexer::{Tok, lex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    pub instrument: String,
    /// `@guitar`, con la arroba: decorador o selección de capa (`riff@piano`).
    pub name: Span,
    /// Solo en decoradores: de la arroba al final de la parte que decora.
    pub part: Option<Span>,
}

/// Palabras que abren un elemento del nivel superior y por eso cierran `part x = ...`.
const TOP: [&str; 5] = ["part", "play", "fn", "val", "import"];

pub fn instrument_marks(src: &str) -> Vec<Mark> {
    // shortcut: con un error léxico (texto sin cerrar) no hay marcas; si molesta, lexear tolerante.
    let Ok(toks) = lex("", src) else {
        return Vec::new();
    };
    let mut marks = Vec::new();
    for i in 0..toks.len().saturating_sub(1) {
        let (Tok::At | Tok::AtGlued, at) = &toks[i] else {
            continue;
        };
        let (Tok::Ident(inst), inst_span) = &toks[i + 1] else {
            continue;
        };
        let decorates = toks[i].0 == Tok::At
            && matches!(toks.get(i + 2), Some((Tok::Ident(k), _)) if k == "part");
        marks.push(Mark {
            instrument: inst.clone(),
            name: at.to(*inst_span),
            part: decorates.then(|| at.to(part_end(&toks, i + 3))),
        });
    }
    marks
}

/// Último token de la parte que empieza en `from` (justo después de `part`). Tolera llaves sin
/// cerrar: una parte nunca contiene un decorador, así que el siguiente `@` suelto la termina.
fn part_end(toks: &[(Tok, Span)], from: usize) -> Span {
    let mut depth = 0usize;
    let mut block = None;
    for j in from..toks.len() {
        let tok = &toks[j].0;
        let ends_item = matches!(tok, Tok::Eof | Tok::At)
            || (depth == 0
                && block == Some(false)
                && (*tok == Tok::Semi
                    || matches!(tok, Tok::Ident(k) if TOP.contains(&k.as_str()))));
        if ends_item {
            return toks[j.saturating_sub(1).max(from - 1)].1;
        }
        match tok {
            Tok::LParen | Tok::LBracket => depth += 1,
            Tok::LBrace => {
                if depth == 0 && block.is_none() {
                    block = Some(true);
                }
                depth += 1;
            }
            Tok::RParen | Tok::RBracket => depth = depth.saturating_sub(1),
            Tok::RBrace => {
                depth = depth.saturating_sub(1);
                if depth == 0 && block == Some(true) {
                    return toks[j].1;
                }
            }
            Tok::Assign if depth == 0 && block.is_none() => block = Some(false),
            _ => {}
        }
    }
    toks[toks.len() - 1].1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(src: &str, s: Span) -> &str {
        &src[s.start..s.end]
    }

    #[test]
    fn decoradores_capas_y_extension_de_cada_parte() {
        let src = "@guitar\npart riff {\n  do(1) [do mi](2)\n}\n\n@drum part r2 = samp.riff@bass >> x\nplay riff";
        let m = instrument_marks(src);
        let got: Vec<_> = m
            .iter()
            .map(|k| {
                (
                    k.instrument.as_str(),
                    text(src, k.name),
                    k.part.map(|p| text(src, p)),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (
                    "guitar",
                    "@guitar",
                    Some("@guitar\npart riff {\n  do(1) [do mi](2)\n}")
                ),
                ("drum", "@drum", Some("@drum part r2 = samp.riff@bass >> x")),
                ("bass", "@bass", None),
            ]
        );
    }

    #[test]
    fn parte_sin_cerrar_termina_en_el_siguiente_decorador() {
        let src = "@a part p {\n  do(1\n@b part q { re(1) }";
        let m = instrument_marks(src);
        assert_eq!(text(src, m[0].part.unwrap()), "@a part p {\n  do(1");
        assert_eq!(text(src, m[1].part.unwrap()), "@b part q { re(1) }");
        // Sin nada después del decorador no hay pánico.
        assert_eq!(instrument_marks("@a part").len(), 1);
        assert!(instrument_marks("@").is_empty());
        assert!(instrument_marks("\"sin cerrar").is_empty());
    }
}
