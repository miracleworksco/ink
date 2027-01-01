use crate::error::{Result, SlicerError};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Tok {
    Num(f64),
    Str(String),
    Regex(String),
    Ident(String),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Question,
    Colon,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    Not,
    RegexMatch,
    RegexNotMatch,
    Eof,
}

pub(super) fn lex(src: &str) -> Result<Vec<Tok>> {
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut toks = Vec::new();
    let mut last_was_regex_op = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if last_was_regex_op && b == b'/' {
            i += 1;
            let mut pat = String::new();
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    if bytes[i + 1] == b'/' {
                        pat.push('/');
                    } else {
                        pat.push('\\');
                        pat.push(bytes[i + 1] as char);
                    }
                    i += 2;
                    continue;
                }
                if bytes[i] == b'/' {
                    i += 1;
                    closed = true;
                    break;
                }
                let ch = src[i..].chars().next().unwrap();
                pat.push(ch);
                i += ch.len_utf8();
            }
            if !closed {
                return Err(SlicerError::InvalidConfig(format!(
                    "unclosed regex literal in template expression `{src}`"
                )));
            }
            toks.push(Tok::Regex(pat));
            last_was_regex_op = false;
            continue;
        }
        last_was_regex_op = false;

        let next = bytes.get(i + 1).copied();
        match (b, next) {
            (b'=', Some(b'=')) => {
                toks.push(Tok::EqEq);
                i += 2;
            }
            (b'=', Some(b'~')) => {
                toks.push(Tok::RegexMatch);
                last_was_regex_op = true;
                i += 2;
            }
            (b'!', Some(b'=')) => {
                toks.push(Tok::NotEq);
                i += 2;
            }
            (b'!', Some(b'~')) => {
                toks.push(Tok::RegexNotMatch);
                last_was_regex_op = true;
                i += 2;
            }
            (b'<', Some(b'=')) => {
                toks.push(Tok::Le);
                i += 2;
            }
            (b'>', Some(b'=')) => {
                toks.push(Tok::Ge);
                i += 2;
            }
            (b'&', Some(b'&')) => {
                toks.push(Tok::And);
                i += 2;
            }
            (b'|', Some(b'|')) => {
                toks.push(Tok::Or);
                i += 2;
            }
            (
                b'(' | b')' | b'[' | b']' | b',' | b'?' | b':' | b'+' | b'-' | b'*' | b'/' | b'%'
                | b'!' | b'<' | b'>',
                _,
            ) => {
                toks.push(match b {
                    b'(' => Tok::LParen,
                    b')' => Tok::RParen,
                    b'[' => Tok::LBracket,
                    b']' => Tok::RBracket,
                    b',' => Tok::Comma,
                    b'?' => Tok::Question,
                    b':' => Tok::Colon,
                    b'+' => Tok::Plus,
                    b'-' => Tok::Minus,
                    b'*' => Tok::Star,
                    b'/' => Tok::Slash,
                    b'%' => Tok::Percent,
                    b'!' => Tok::Not,
                    b'<' => Tok::Lt,
                    _ => Tok::Gt,
                });
                i += 1;
            }
            (b'"' | b'\'', _) => {
                let quote = b;
                i += 1;
                let mut s = String::new();
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        match bytes[i + 1] {
                            b'n' => s.push('\n'),
                            b't' => s.push('\t'),
                            b'r' => s.push('\r'),
                            other => s.push(other as char),
                        }
                        i += 2;
                        continue;
                    }
                    if bytes[i] == quote {
                        i += 1;
                        closed = true;
                        break;
                    }
                    let ch = src[i..].chars().next().unwrap();
                    s.push(ch);
                    i += ch.len_utf8();
                }
                if !closed {
                    return Err(SlicerError::InvalidConfig(format!(
                        "unclosed string literal in template expression `{src}`"
                    )));
                }
                toks.push(Tok::Str(s));
            }
            (c, _)
                if c.is_ascii_digit()
                    || (c == b'.' && next.is_some_and(|n| n.is_ascii_digit())) =>
            {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b'.' {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                if i < bytes.len() && matches!(bytes[i], b'e' | b'E') {
                    let save = i;
                    i += 1;
                    if i < bytes.len() && matches!(bytes[i], b'+' | b'-') {
                        i += 1;
                    }
                    let exp_start = i;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i == exp_start {
                        i = save;
                    }
                }
                let n: f64 = src[start..i].parse().map_err(|_| {
                    SlicerError::InvalidConfig(format!(
                        "invalid number `{}` in template expression `{src}`",
                        &src[start..i]
                    ))
                })?;
                toks.push(Tok::Num(n));
            }
            (c, _) if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let ident = &src[start..i];
                toks.push(match ident {
                    "and" => Tok::And,
                    "or" => Tok::Or,
                    "not" => Tok::Not,
                    _ => Tok::Ident(ident.to_string()),
                });
            }
            _ => {
                return Err(SlicerError::InvalidConfig(format!(
                    "unexpected character '{}' in template expression `{src}`",
                    src[i..].chars().next().unwrap_or('?')
                )));
            }
        }
    }

    toks.push(Tok::Eof);
    Ok(toks)
}

#[derive(Debug)]
pub(super) enum Expr {
    Num(f64),
    Bool(bool),
    Str(String),
    Var(String),
    Index(Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    Unary {
        op: UnaryOp,
        rhs: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Regex {
        negate: bool,
        lhs: Box<Expr>,
        pattern: RegexPat,
    },
    Ternary {
        cond: Box<Expr>,
        then_br: Box<Expr>,
        else_br: Box<Expr>,
    },
}

#[derive(Clone, Copy, Debug)]
pub(super) enum UnaryOp {
    Neg,
    Pos,
    Not,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum BinaryOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

#[derive(Debug)]
pub(super) enum RegexPat {
    Literal(String),
    Dynamic(Box<Expr>),
}

pub(super) fn parse_expr(src: &str) -> Result<Expr> {
    let toks = lex(src)?;
    let mut parser = ExprParser { toks, pos: 0, src };
    let ast = parser.parse_ternary()?;
    if *parser.peek() != Tok::Eof {
        return Err(SlicerError::InvalidConfig(format!(
            "unexpected trailing token {:?} in template expression `{src}`",
            parser.peek()
        )));
    }
    Ok(ast)
}

struct ExprParser<'a> {
    toks: Vec<Tok>,
    pos: usize,
    src: &'a str,
}

impl<'a> ExprParser<'a> {
    fn peek(&self) -> &Tok {
        self.toks.get(self.pos).unwrap_or(&Tok::Eof)
    }

    fn bump(&mut self) -> Tok {
        let t = self.peek().clone();
        if self.pos < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn expect(&mut self, want: Tok) -> Result<()> {
        if *self.peek() == want {
            self.bump();
            Ok(())
        } else {
            Err(SlicerError::InvalidConfig(format!(
                "expected {:?}, got {:?} in template expression `{}`",
                want,
                self.peek(),
                self.src
            )))
        }
    }

    fn parse_ternary(&mut self) -> Result<Expr> {
        let cond = self.parse_or()?;
        if *self.peek() == Tok::Question {
            self.bump();
            let then_br = self.parse_ternary()?;
            self.expect(Tok::Colon)?;
            let else_br = self.parse_ternary()?;
            Ok(Expr::Ternary {
                cond: Box::new(cond),
                then_br: Box::new(then_br),
                else_br: Box::new(else_br),
            })
        } else {
            Ok(cond)
        }
    }

    fn parse_left_assoc(
        &mut self,
        next: fn(&mut Self) -> Result<Expr>,
        map_op: fn(&Tok) -> Option<BinaryOp>,
    ) -> Result<Expr> {
        let mut lhs = next(self)?;
        while let Some(op) = map_op(self.peek()) {
            self.bump();
            let rhs = next(self)?;
            lhs = Expr::Binary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
            };
        }
        Ok(lhs)
    }

    fn parse_or(&mut self) -> Result<Expr> {
        self.parse_left_assoc(Self::parse_and, |t| (*t == Tok::Or).then_some(BinaryOp::Or))
    }

    fn parse_and(&mut self) -> Result<Expr> {
        self.parse_left_assoc(Self::parse_equality, |t| {
            (*t == Tok::And).then_some(BinaryOp::And)
        })
    }

    fn parse_equality(&mut self) -> Result<Expr> {
        let mut lhs = self.parse_comparison()?;
        loop {
            match self.peek() {
                Tok::EqEq | Tok::NotEq => {
                    let op = if *self.peek() == Tok::EqEq {
                        BinaryOp::Eq
                    } else {
                        BinaryOp::Ne
                    };
                    self.bump();
                    let rhs = self.parse_comparison()?;
                    lhs = Expr::Binary {
                        op,
                        lhs: Box::new(lhs),
                        rhs: Box::new(rhs),
                    };
                }
                Tok::RegexMatch | Tok::RegexNotMatch => {
                    let negate = *self.peek() == Tok::RegexNotMatch;
                    self.bump();
                    let pattern = match self.peek().clone() {
                        Tok::Regex(p) => {
                            self.bump();
                            RegexPat::Literal(p)
                        }
                        _ => RegexPat::Dynamic(Box::new(self.parse_comparison()?)),
                    };
                    lhs = Expr::Regex {
                        negate,
                        lhs: Box::new(lhs),
                        pattern,
                    };
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_comparison(&mut self) -> Result<Expr> {
        self.parse_left_assoc(Self::parse_additive, |t| match t {
            Tok::Lt => Some(BinaryOp::Lt),
            Tok::Le => Some(BinaryOp::Le),
            Tok::Gt => Some(BinaryOp::Gt),
            Tok::Ge => Some(BinaryOp::Ge),
            _ => None,
        })
    }

    fn parse_additive(&mut self) -> Result<Expr> {
        self.parse_left_assoc(Self::parse_multiplicative, |t| match t {
            Tok::Plus => Some(BinaryOp::Add),
            Tok::Minus => Some(BinaryOp::Sub),
            _ => None,
        })
    }

    fn parse_multiplicative(&mut self) -> Result<Expr> {
        self.parse_left_assoc(Self::parse_unary, |t| match t {
            Tok::Star => Some(BinaryOp::Mul),
            Tok::Slash => Some(BinaryOp::Div),
            Tok::Percent => Some(BinaryOp::Rem),
            _ => None,
        })
    }

    fn parse_unary(&mut self) -> Result<Expr> {
        let op = match self.peek() {
            Tok::Minus => UnaryOp::Neg,
            Tok::Plus => UnaryOp::Pos,
            Tok::Not => UnaryOp::Not,
            _ => return self.parse_postfix(),
        };
        self.bump();
        Ok(Expr::Unary {
            op,
            rhs: Box::new(self.parse_unary()?),
        })
    }

    fn parse_postfix(&mut self) -> Result<Expr> {
        let mut expr = self.parse_primary()?;
        while *self.peek() == Tok::LBracket {
            self.bump();
            let idx = self.parse_ternary()?;
            self.expect(Tok::RBracket)?;
            expr = Expr::Index(Box::new(expr), Box::new(idx));
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr> {
        match self.bump() {
            Tok::Num(n) => Ok(Expr::Num(n)),
            Tok::Str(s) => Ok(Expr::Str(s)),
            Tok::Ident(name) => {
                if *self.peek() == Tok::LParen {
                    self.bump();
                    let mut args = Vec::new();
                    if *self.peek() != Tok::RParen {
                        loop {
                            args.push(self.parse_ternary()?);
                            if *self.peek() == Tok::Comma {
                                self.bump();
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(Tok::RParen)?;
                    Ok(Expr::Call(name, args))
                } else {
                    match name.as_str() {
                        "true" => Ok(Expr::Bool(true)),
                        "false" => Ok(Expr::Bool(false)),
                        _ => Ok(Expr::Var(name)),
                    }
                }
            }
            Tok::LParen => {
                let v = self.parse_ternary()?;
                self.expect(Tok::RParen)?;
                Ok(v)
            }
            other => Err(SlicerError::InvalidConfig(format!(
                "unexpected token {:?} in template expression `{}`",
                other, self.src
            ))),
        }
    }
}
