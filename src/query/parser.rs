use crate::config::MediaType;
use crate::db::tags::normalize_tag;
use crate::error::{Error, Result};
use crate::query::lexer::{tokenize, Token, TokenKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Tag(String),
    ExactTag(String),
    MediaType(MediaType),
    PathContains(String),
    Untagged,
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
}

pub fn parse_query(input: &str) -> Result<Option<Expr>> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return Ok(None);
    }

    let mut parser = Parser {
        tokens: &tokens,
        idx: 0,
        input_len: input.len(),
    };
    let expr = parser.parse_or()?;
    if let Some(tok) = parser.peek() {
        return Err(Error::QueryParse {
            pos: tok.pos,
            message: format!("unexpected token {:?}", tok.kind),
        });
    }
    Ok(Some(expr))
}

struct Parser<'a> {
    tokens: &'a [Token],
    idx: usize,
    input_len: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.tokens.get(self.idx)
    }

    fn next(&mut self) -> Option<&'a Token> {
        let tok = self.tokens.get(self.idx)?;
        self.idx += 1;
        Some(tok)
    }

    fn parse_or(&mut self) -> Result<Expr> {
        let mut left = self.parse_and()?;
        while matches!(self.peek().map(|t| &t.kind), Some(TokenKind::Or)) {
            self.next();
            let right = self.parse_and()?;
            left = Expr::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr> {
        let mut left = self.parse_not()?;
        loop {
            match self.peek().map(|t| &t.kind) {
                Some(TokenKind::And) => {
                    self.next();
                    let right = self.parse_not()?;
                    left = Expr::And(Box::new(left), Box::new(right));
                }
                // Implicit AND between adjacent primaries / NOT expressions
                Some(
                    TokenKind::Not
                    | TokenKind::LParen
                    | TokenKind::Exact
                    | TokenKind::Atom(_),
                ) => {
                    let right = self.parse_not()?;
                    left = Expr::And(Box::new(left), Box::new(right));
                }
                _ => break,
            }
        }
        Ok(left)
    }

    fn parse_not(&mut self) -> Result<Expr> {
        if matches!(self.peek().map(|t| &t.kind), Some(TokenKind::Not)) {
            self.next();
            let inner = self.parse_not()?;
            return Ok(Expr::Not(Box::new(inner)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Expr> {
        let Some(tok) = self.next() else {
            return Err(Error::QueryParse {
                pos: self.input_len,
                message: "unexpected end of query".to_string(),
            });
        };

        match &tok.kind {
            TokenKind::LParen => {
                let expr = self.parse_or()?;
                match self.next() {
                    Some(t) if t.kind == TokenKind::RParen => Ok(expr),
                    Some(t) => Err(Error::QueryParse {
                        pos: t.pos,
                        message: "expected closing ')'".to_string(),
                    }),
                    None => Err(Error::QueryParse {
                        pos: tok.pos,
                        message: "unclosed '('".to_string(),
                    }),
                }
            }
            TokenKind::Exact => {
                let Some(atom_tok) = self.next() else {
                    return Err(Error::QueryParse {
                        pos: tok.pos,
                        message: "expected tag name after '='".to_string(),
                    });
                };
                match &atom_tok.kind {
                    TokenKind::Atom(raw) => {
                        let norm = normalize_tag(raw).map_err(|e| Error::QueryParse {
                            pos: atom_tok.pos,
                            message: e.to_string(),
                        })?;
                        Ok(Expr::ExactTag(norm))
                    }
                    other => Err(Error::QueryParse {
                        pos: atom_tok.pos,
                        message: format!("expected tag name after '=', found {other:?}"),
                    }),
                }
            }
            TokenKind::Atom(raw) => parse_atom(raw, tok.pos),
            other => Err(Error::QueryParse {
                pos: tok.pos,
                message: format!("unexpected token {other:?}"),
            }),
        }
    }
}

fn parse_atom(raw: &str, pos: usize) -> Result<Expr> {
    if raw.eq_ignore_ascii_case("untagged") {
        return Ok(Expr::Untagged);
    }

    if let Some((prefix, val)) = raw.split_once(':') {
        if prefix.eq_ignore_ascii_case("type") {
            let mt = MediaType::parse(val).ok_or_else(|| Error::QueryParse {
                pos,
                message: format!(
                    "unknown media type '{val}' (expected image, video, audio, or other)"
                ),
            })?;
            return Ok(Expr::MediaType(mt));
        }
        if prefix.eq_ignore_ascii_case("path") {
            if val.is_empty() {
                return Err(Error::QueryParse {
                    pos,
                    message: "path filter cannot be empty".to_string(),
                });
            }
            return Ok(Expr::PathContains(val.to_string()));
        }
    }

    let norm = normalize_tag(raw).map_err(|e| Error::QueryParse {
        pos,
        message: e.to_string(),
    })?;
    Ok(Expr::Tag(norm))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_boolean_precedence() {
        let ast = parse_query("(viajes/peru OR viajes/bolivia) AND nocturna AND NOT borrador")
            .unwrap()
            .unwrap();
        assert_eq!(
            ast,
            Expr::And(
                Box::new(Expr::And(
                    Box::new(Expr::Or(
                        Box::new(Expr::Tag("viajes/peru".into())),
                        Box::new(Expr::Tag("viajes/bolivia".into())),
                    )),
                    Box::new(Expr::Tag("nocturna".into())),
                )),
                Box::new(Expr::Not(Box::new(Expr::Tag("borrador".into())))),
            )
        );
    }

    #[test]
    fn parses_implicit_and_and_shortcuts() {
        let ast = parse_query("type:image =arte -wip path:\"my photos\"")
            .unwrap()
            .unwrap();
        assert_eq!(
            ast,
            Expr::And(
                Box::new(Expr::And(
                    Box::new(Expr::And(
                        Box::new(Expr::MediaType(MediaType::Image)),
                        Box::new(Expr::ExactTag("arte".into())),
                    )),
                    Box::new(Expr::Not(Box::new(Expr::Tag("wip".into())))),
                )),
                Box::new(Expr::PathContains("my photos".into())),
            )
        );
    }

    #[test]
    fn empty_query_is_none() {
        assert_eq!(parse_query("   ").unwrap(), None);
    }

    #[test]
    fn rejects_unclosed_paren() {
        assert!(parse_query("(arte AND 3d").is_err());
    }
}
