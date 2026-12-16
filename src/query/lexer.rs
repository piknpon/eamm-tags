use crate::error::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    LParen,
    RParen,
    And,
    Or,
    Not,
    Exact,
    Atom(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub pos: usize,
}

pub fn tokenize(input: &str) -> Result<Vec<Token>> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let ch = input[i..].chars().next().unwrap_or('\0');
        if ch.is_whitespace() {
            i += ch.len_utf8();
            continue;
        }

        let start = i;
        match ch {
            '(' => {
                tokens.push(Token {
                    kind: TokenKind::LParen,
                    pos: start,
                });
                i += 1;
            }
            ')' => {
                tokens.push(Token {
                    kind: TokenKind::RParen,
                    pos: start,
                });
                i += 1;
            }
            '!' | '-' => {
                tokens.push(Token {
                    kind: TokenKind::Not,
                    pos: start,
                });
                i += 1;
            }
            '&' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b'&' {
                    i += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::And,
                    pos: start,
                });
            }
            '|' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b'|' {
                    i += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::Or,
                    pos: start,
                });
            }
            '=' => {
                tokens.push(Token {
                    kind: TokenKind::Exact,
                    pos: start,
                });
                i += 1;
            }
            '"' | '\'' => {
                let quote = ch;
                i += 1;
                let mut val = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    let c = input[i..].chars().next().unwrap_or('\0');
                    i += c.len_utf8();
                    if c == '\\' && i < bytes.len() {
                        let esc = input[i..].chars().next().unwrap_or('\0');
                        i += esc.len_utf8();
                        val.push(esc);
                    } else if c == quote {
                        closed = true;
                        break;
                    } else {
                        val.push(c);
                    }
                }
                if !closed {
                    return Err(Error::QueryParse {
                        pos: start,
                        message: "unterminated quoted string".to_string(),
                    });
                }
                tokens.push(Token {
                    kind: TokenKind::Atom(val),
                    pos: start,
                });
            }
            _ => {
                let mut val = String::new();
                while i < bytes.len() {
                    let c = input[i..].chars().next().unwrap_or('\0');
                    if c.is_whitespace() || matches!(c, '(' | ')' | '!' | '&' | '|' | '=') {
                        break;
                    }
                    // Allow quoted value right after `prefix:` (e.g. `path:"my photos"`)
                    if c == '"' || c == '\'' {
                        let quote = c;
                        i += 1;
                        let mut closed = false;
                        while i < bytes.len() {
                            let qc = input[i..].chars().next().unwrap_or('\0');
                            i += qc.len_utf8();
                            if qc == '\\' && i < bytes.len() {
                                let esc = input[i..].chars().next().unwrap_or('\0');
                                i += esc.len_utf8();
                                val.push(esc);
                            } else if qc == quote {
                                closed = true;
                                break;
                            } else {
                                val.push(qc);
                            }
                        }
                        if !closed {
                            return Err(Error::QueryParse {
                                pos: start,
                                message: "unterminated quoted value".to_string(),
                            });
                        }
                        break;
                    }
                    val.push(c);
                    i += c.len_utf8();
                }

                let kind = match val.as_str() {
                    "AND" | "and" => TokenKind::And,
                    "OR" | "or" => TokenKind::Or,
                    "NOT" | "not" => TokenKind::Not,
                    _ => TokenKind::Atom(val),
                };
                tokens.push(Token { kind, pos: start });
            }
        }
    }

    Ok(tokens)
}
