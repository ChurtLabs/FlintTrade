//! Splits code into words, numbers and marks.

use crate::file::Problem;

/// A piece of code and the line it is on.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: Kind,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Name(String),
    /// A number as written.
    Number(String),
    Text(String),
    Mark(&'static str),
    Comment(String),
    /// The end of a line of code.
    Newline,
    Indent,
    Dedent,
    End,
}

/// Longest first, so `<=` is not read as `<`.
const MARKS: &[&str] = &[
    "==", "!=", "<=", ">=", "<", ">", "=", "+", "-", "*", "/", "%", "(", ")", "[", "]", ",", ":",
    ".",
];

pub fn problem(line: usize, message: impl Into<String>) -> Problem {
    Problem {
        place: format!("line {line}"),
        message: message.into(),
    }
}

struct Comment {
    text: String,
    indent: usize,
    line: usize,
}

/// Splits `source` into tokens.
pub fn lex(source: &str) -> Result<Vec<Token>, Problem> {
    let mut tokens = Vec::new();
    let mut indents = vec![0_usize];
    // Comments on lines of their own, until the next line of code shows which
    // block they belong to.
    let mut held: Vec<Comment> = Vec::new();
    // Comments inside brackets or after code, until the line of code ends.
    let mut beside: Vec<Token> = Vec::new();
    let mut brackets = 0_usize;
    let mut last = 1;
    for (index, line) in source.split('\n').enumerate() {
        let number = index + 1;
        last = number;
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim_start_matches(' ');
        let indent = line.len() - trimmed.len();
        if trimmed.trim().is_empty() {
            continue;
        }
        if trimmed.starts_with('\t') {
            return Err(problem(number, "indent with spaces, not tabs"));
        }
        if brackets == 0 {
            if let Some(comment) = trimmed.strip_prefix('#') {
                held.push(Comment {
                    text: comment_text(comment),
                    indent,
                    line: number,
                });
                continue;
            }
            set_indent(&mut tokens, &mut indents, &mut held, indent, number)?;
        }
        lex_line(trimmed, number, &mut tokens, &mut beside, &mut brackets)?;
        if brackets == 0 {
            tokens.append(&mut beside);
            tokens.push(Token {
                kind: Kind::Newline,
                line: number,
            });
        }
    }
    if brackets > 0 {
        return Err(problem(last, "a bracket is never closed"));
    }
    set_indent(&mut tokens, &mut indents, &mut held, 0, last)?;
    tokens.push(Token {
        kind: Kind::End,
        line: last,
    });
    Ok(tokens)
}

fn comment_text(comment: &str) -> String {
    comment.strip_prefix(' ').unwrap_or(comment).to_owned()
}

/// Opens or closes blocks for a line of code at `indent`, giving each held
/// comment to the block it is indented for.
fn set_indent(
    tokens: &mut Vec<Token>,
    indents: &mut Vec<usize>,
    held: &mut Vec<Comment>,
    indent: usize,
    line: usize,
) -> Result<(), Problem> {
    let token = |kind| Token { kind, line };
    let mut comments = std::mem::take(held).into_iter().peekable();
    let current = indents.last().copied().unwrap_or(0);
    if indent > current {
        indents.push(indent);
        tokens.push(token(Kind::Indent));
    }
    while let Some(&open) = indents.last()
        && open > indent
    {
        while let Some(comment) = comments.next_if(|comment| comment.indent >= open) {
            tokens.push(Token {
                kind: Kind::Comment(comment.text),
                line: comment.line,
            });
        }
        indents.pop();
        tokens.push(token(Kind::Dedent));
    }
    if indents.last() != Some(&indent) {
        return Err(problem(
            line,
            "this line is not indented like the ones around it",
        ));
    }
    tokens.extend(comments.map(|comment| Token {
        kind: Kind::Comment(comment.text),
        line: comment.line,
    }));
    Ok(())
}

fn lex_line(
    text: &str,
    line: usize,
    tokens: &mut Vec<Token>,
    beside: &mut Vec<Token>,
    brackets: &mut usize,
) -> Result<(), Problem> {
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let (kind, length) = match first {
            ' ' => {
                rest = &rest[1..];
                continue;
            }
            '#' => {
                beside.push(Token {
                    kind: Kind::Comment(comment_text(&rest[1..])),
                    line,
                });
                return Ok(());
            }
            '"' | '\'' => {
                let (text, length) = lex_text(rest, first, line)?;
                (Kind::Text(text), length)
            }
            _ if first.is_ascii_digit()
                || (first == '.' && rest[1..].starts_with(|c: char| c.is_ascii_digit())) =>
            {
                let length = number_length(rest);
                let number = rest[..length].replace('_', "");
                if !number.parse::<f64>().is_ok_and(f64::is_finite) {
                    return Err(problem(
                        line,
                        format!("{} is not a number", &rest[..length]),
                    ));
                }
                (Kind::Number(number), length)
            }
            _ if first.is_ascii_alphabetic() || first == '_' => {
                let length = rest
                    .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .unwrap_or(rest.len());
                (Kind::Name(rest[..length].to_owned()), length)
            }
            _ => {
                let Some(mark) = MARKS.iter().find(|mark| rest.starts_with(**mark)) else {
                    return Err(problem(line, format!("{first:?} means nothing here")));
                };
                match *mark {
                    "(" | "[" => *brackets += 1,
                    ")" | "]" => {
                        *brackets = brackets.checked_sub(1).ok_or_else(|| {
                            problem(line, "a bracket closes that was never opened")
                        })?;
                    }
                    _ => {}
                }
                (Kind::Mark(mark), mark.len())
            }
        };
        tokens.push(Token { kind, line });
        rest = &rest[length..];
    }
    Ok(())
}

/// The length of the number that starts `text`: digits, a point, and an
/// exponent with its sign.
fn number_length(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut length = 0;
    while let Some(&byte) = bytes.get(length) {
        let sign = matches!(byte, b'+' | b'-') && matches!(bytes[length - 1], b'e' | b'E');
        if !(byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_') || sign) {
            break;
        }
        length += 1;
    }
    length
}

/// The text between quotes that starts `text`, and its length with them.
fn lex_text(text: &str, quote: char, line: usize) -> Result<(String, usize), Problem> {
    let mut value = String::new();
    let mut chars = text.char_indices().skip(1);
    while let Some((index, c)) = chars.next() {
        match c {
            _ if c == quote => return Ok((value, index + 1)),
            '\\' => match chars.next() {
                Some((_, c @ ('\\' | '"' | '\''))) => value.push(c),
                _ => return Err(problem(line, "a \\ in text goes before \\ or a quote")),
            },
            _ => value.push(c),
        }
    }
    Err(problem(line, "the text has no closing quote"))
}
