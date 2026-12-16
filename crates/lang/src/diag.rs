//! Source spans and compiler diagnostics.
//!
//! Errors are rendered in the familiar rustc style:
//!
//! ```text
//! error: expected `}`, found `fn`
//!  --> bot.gut:3:5
//!   |
//! 3 |     fn act(s: State) -> Action {
//!   |     ^^ unexpected `fn`
//! ```

use std::fmt::Write;

/// A byte range in the source text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Span {
        Span {
            start: start as u32,
            end: end as u32,
        }
    }

    /// The smallest span covering both `self` and `other`.
    pub fn to(self, other: Span) -> Span {
        Span {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub message: String,
    pub span: Span,
    /// Short text printed under the carets.
    pub label: String,
    pub notes: Vec<String>,
}

impl Diagnostic {
    pub fn error(message: impl Into<String>, span: Span) -> Diagnostic {
        Diagnostic {
            message: message.into(),
            span,
            label: String::new(),
            notes: Vec::new(),
        }
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Diagnostic {
        self.label = label.into();
        self
    }

    pub fn with_note(mut self, note: impl Into<String>) -> Diagnostic {
        self.notes.push(note.into());
        self
    }

    /// Renders the diagnostic against the source it refers to.
    pub fn render(&self, src: &str, file: &str) -> String {
        let loc = Location::of(src, self.span.start as usize);
        let line_text = &src[loc.line_start..loc.line_end];
        let line_no = (loc.line + 1).to_string();
        let gutter = " ".repeat(line_no.len());

        // Carets cover the span, clipped to the first line, at least one wide.
        let span_end = (self.span.end as usize).clamp(loc.offset, loc.line_end);
        let width = src[loc.offset..span_end].chars().count().max(1);
        let pad: String = line_text[..loc.offset - loc.line_start]
            .chars()
            .map(|c| if c == '\t' { '\t' } else { ' ' })
            .collect();

        let mut out = String::new();
        let _ = writeln!(out, "error: {}", self.message);
        let _ = writeln!(out, "{gutter}--> {file}:{}:{}", loc.line + 1, loc.col + 1);
        let _ = writeln!(out, "{gutter} |");
        let _ = writeln!(out, "{line_no} | {line_text}");
        let _ = write!(out, "{gutter} | {pad}{}", "^".repeat(width));
        if !self.label.is_empty() {
            let _ = write!(out, " {}", self.label);
        }
        out.push('\n');
        for note in &self.notes {
            let _ = writeln!(out, "{gutter} = note: {note}");
        }
        out
    }
}

/// Line and column (both zero-based, column in characters) of a byte offset.
#[derive(Debug, PartialEq, Eq)]
pub struct Location {
    pub line: usize,
    pub col: usize,
    pub offset: usize,
    pub line_start: usize,
    pub line_end: usize,
}

impl Location {
    pub fn of(src: &str, offset: usize) -> Location {
        let offset = offset.min(src.len());
        let line_start = src[..offset].rfind('\n').map_or(0, |i| i + 1);
        let line_end = src[offset..].find('\n').map_or(src.len(), |i| offset + i);
        let line_end = if src[line_start..line_end].ends_with('\r') {
            line_end - 1
        } else {
            line_end
        };
        Location {
            line: src[..line_start].matches('\n').count(),
            col: src[line_start..offset].chars().count(),
            offset,
            line_start,
            line_end,
        }
    }
}

/// Renders a list of diagnostics, separated by blank lines.
pub fn render_all(diags: &[Diagnostic], src: &str, file: &str) -> String {
    diags
        .iter()
        .map(|d| d.render(src, file))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_of_offsets() {
        let src = "ab\ncd\n";
        assert_eq!(Location::of(src, 0).line, 0);
        let l = Location::of(src, 4);
        assert_eq!((l.line, l.col), (1, 1));
        assert_eq!(&src[l.line_start..l.line_end], "cd");
    }

    #[test]
    fn renders_caret_under_span() {
        let src = "bot X {\n  let y = 1\n}\n";
        let d = Diagnostic::error("expected `fn` or `var`", Span::new(10, 13))
            .with_label("found `let`")
            .with_note("bots contain only functions and vars");
        let expected = "\
error: expected `fn` or `var`
 --> bot.gut:2:3
  |
2 |   let y = 1
  |   ^^^ found `let`
  = note: bots contain only functions and vars
";
        assert_eq!(d.render(src, "bot.gut"), expected);
    }

    #[test]
    fn span_at_end_of_file_gets_one_caret() {
        let src = "bot X {";
        let d = Diagnostic::error("unexpected end of file", Span::new(7, 7));
        assert!(d.render(src, "f.gut").contains("|        ^\n"));
    }
}
