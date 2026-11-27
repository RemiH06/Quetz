use std::fmt;

/// Rango de bytes dentro de un archivo fuente.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Span { start, end }
    }

    pub fn to(self, other: Span) -> Span {
        Span::new(self.start, other.end)
    }
}

/// Error de usuario con posición, listo para mostrar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub message: String,
    pub span: Span,
    line_text: String,
    width: usize,
}

impl Diagnostic {
    pub fn new(file: &str, src: &str, span: Span, message: impl Into<String>) -> Self {
        let start = span.start.min(src.len());
        let end = span.end.clamp(start, src.len());
        let line_start = src[..start].rfind('\n').map_or(0, |i| i + 1);
        let line_end = src[start..].find('\n').map_or(src.len(), |i| start + i);
        Diagnostic {
            file: file.to_string(),
            line: src[..start].matches('\n').count() + 1,
            col: src[line_start..start].chars().count() + 1,
            message: message.into(),
            span,
            line_text: src[line_start..line_end].trim_end_matches('\r').to_string(),
            width: src[start..end.min(line_end)].chars().count().max(1),
        }
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{}:{}:{}: error: {}",
            self.file, self.line, self.col, self.message
        )?;
        writeln!(f, "    {}", self.line_text)?;
        write!(
            f,
            "    {}{}",
            " ".repeat(self.col - 1),
            "^".repeat(self.width)
        )
    }
}
