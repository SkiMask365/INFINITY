//! Tokenize an INFINITY source file while preserving UTF-8 byte positions.
use infinity_ast::{Diagnostic, Span};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Name(String),
    Int(String),
    Text(String),
    Fn,
    Let,
    Mut,
    If,
    Else,
    True,
    False,
    While,
    Struct,
    Enum,
    Match,
    Mod,
    Trait,
    Impl,
    For,
    Async,
    Await,
    Intent,
    Requires,
    Ensures,
    Candidate,
    LeftParen,
    RightParen,
    LeftBrace,
    RightBrace,
    Comma,
    Semi,
    Colon,
    Path,
    Dot,
    Arrow,
    FatArrow,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Equal,
    Bang,
    EqEq,
    NotEq,
    Less,
    LessEq,
    Greater,
    GreaterEq,
    And,
    Or,
    Pipe,
    Eof,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub span: Span,
}

fn keyword(word: &str) -> Kind {
    use Kind::*;
    match word {
        "fn" => Fn,
        "let" => Let,
        "mut" => Mut,
        "if" => If,
        "else" => Else,
        "true" => True,
        "false" => False,
        "while" => While,
        "struct" => Struct,
        "enum" => Enum,
        "match" => Match,
        "mod" => Mod,
        "trait" => Trait,
        "impl" => Impl,
        "for" => For,
        "async" => Async,
        "await" => Await,
        "intent" => Intent,
        "requires" => Requires,
        "ensures" => Ensures,
        "candidate" => Candidate,
        _ => Name(word.to_owned()),
    }
}

/// Lex UTF-8 source. Identifiers are ASCII. Strings preserve Unicode.
pub fn lex(source: &str) -> Result<Vec<Token>, Diagnostic> {
    use Kind::*;
    if source.len() > 1_048_576 {
        return Err(Diagnostic::new(Span::default(), "source exceeds 1 MiB"));
    }
    let mut chars = source.char_indices().peekable();
    let mut tokens = Vec::new();
    while let Some((start, ch)) = chars.next() {
        let span = |end| Span { start, end };
        let single = || span(start + ch.len_utf8());
        let kind = match ch {
            x if x.is_whitespace() => continue,
            '/' if chars.next_if(|&(_, c)| c == '/').is_some() => {
                while chars.next_if(|&(_, c)| c != '\n').is_some() {}
                continue;
            }
            x if x.is_ascii_alphabetic() || x == '_' => {
                while chars
                    .next_if(|&(_, c)| c.is_ascii_alphanumeric() || c == '_')
                    .is_some()
                {}
                keyword(&source[start..chars.peek().map_or(source.len(), |&(n, _)| n)])
            }
            x if x.is_ascii_digit() => {
                while chars.next_if(|&(_, c)| c.is_ascii_digit()).is_some() {}
                Int(source[start..chars.peek().map_or(source.len(), |&(n, _)| n)].to_owned())
            }
            '"' => {
                let mut value = String::new();
                loop {
                    match chars.next() {
                        Some((_, '"')) => break,
                        Some((_, '\\')) => {
                            let escape = match chars.next() {
                                Some((_, 'n')) => '\n',
                                Some((_, 'r')) => '\r',
                                Some((_, 't')) => '\t',
                                Some((_, '"')) => '"',
                                Some((_, '\\')) => '\\',
                                _ => {
                                    return Err(Diagnostic::new(single(), "invalid string escape"));
                                }
                            };
                            value.push(escape);
                        }
                        Some((_, '\n' | '\r')) | None => {
                            return Err(Diagnostic::new(single(), "unterminated string"));
                        }
                        Some((_, c)) => value.push(c),
                    }
                }
                Text(value)
            }
            '(' => LeftParen,
            ')' => RightParen,
            '{' => LeftBrace,
            '}' => RightBrace,
            ',' => Comma,
            ';' => Semi,
            '.' => Dot,
            '+' => Plus,
            '*' => Star,
            '/' => Slash,
            '%' => Percent,
            ':' if chars.next_if(|&(_, c)| c == ':').is_some() => Path,
            ':' => Colon,
            '-' if chars.next_if(|&(_, c)| c == '>').is_some() => Arrow,
            '-' => Minus,
            '=' if chars.next_if(|&(_, c)| c == '=').is_some() => EqEq,
            '=' if chars.next_if(|&(_, c)| c == '>').is_some() => FatArrow,
            '=' => Equal,
            '!' if chars.next_if(|&(_, c)| c == '=').is_some() => NotEq,
            '!' => Bang,
            '<' if chars.next_if(|&(_, c)| c == '=').is_some() => LessEq,
            '<' => Less,
            '>' if chars.next_if(|&(_, c)| c == '=').is_some() => GreaterEq,
            '>' => Greater,
            '&' if chars.next_if(|&(_, c)| c == '&').is_some() => And,
            '|' if chars.next_if(|&(_, c)| c == '|').is_some() => Or,
            '|' => Pipe,
            _ => {
                return Err(Diagnostic::new(
                    single(),
                    format!("unexpected character {ch:?}"),
                ));
            }
        };
        let end = chars.peek().map_or(source.len(), |&(n, _)| n);
        tokens.push(Token {
            kind,
            span: span(end),
        });
    }
    tokens.push(Token {
        kind: Eof,
        span: Span {
            start: source.len(),
            end: source.len(),
        },
    });
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_inside_strings_preserves_offsets() {
        let tokens = lex(r#" "∞\n" // skip"#).unwrap();
        assert_eq!(tokens[0].kind, Kind::Text("∞\n".into()));
        assert_eq!(tokens[0].span, Span { start: 1, end: 8 });
        assert!(lex("&").is_err());
    }
}
