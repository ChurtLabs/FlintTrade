//! Reads the text of an AmiBroker formula into statements.

use super::Read;

/// The deepest brackets and blocks may go inside each other.
const DEEPEST: u32 = 120;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Text(String),
    Word(String),
    Sign(&'static str),
    /// A line that begins with `#`.
    Order(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Number(f64),
    Text(String),
    /// A name as it was written; AmiBroker does not tell capitals apart.
    Name(String),
    Call(String, Vec<Node>),
    /// `NOT` or `-`.
    Before(&'static str, Box<Node>),
    Between(&'static str, Box<Node>, Box<Node>),
    /// A name given a value, also by `+=` and the like.
    Give(String, Box<Node>),
    /// One certain candle of an array given a value.
    GiveOne(String, Box<Node>, Box<Node>),
    /// One certain candle of an array.
    One(Box<Node>, Box<Node>),
    /// A call to another program.
    Outside,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    /// Its place in the list of what became of each statement.
    pub id: usize,
    pub first: usize,
    pub last: usize,
    pub depth: u32,
    pub does: Does,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Does {
    Value(Node),
    If(Node, Vec<Stmt>, Vec<Stmt>),
    /// `for`: what it starts with, how long it goes on, what it does after
    /// each time, and what it repeats.
    For(Option<Node>, Option<Node>, Option<Node>, Vec<Stmt>),
    Break,
    Continue,
    /// Another loop or a `switch`: the names it gives a value, and whether it
    /// calls another program.
    Loop(Vec<String>, bool),
    Function(String, Vec<String>, Vec<Stmt>),
    Return(Option<Node>),
    Local(Vec<String>),
    /// Takes in another file.
    Include,
    Nothing,
}

const SIGNS: &[&str] = &[
    "++", "--", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
    "+", "-", "*", "/", "%", "^", "<", ">", "=", "!", "&", "|", "(", ")", "[", "]", "{", "}", ",",
    ";", ".", ":", "?", "@",
];

/// The words and signs, each with its line.
fn tokens(source: &str) -> Read<Vec<(Token, usize)>> {
    let mut found = Vec::new();
    let mut rest = source;
    let mut line = 1;
    while let Some(c) = rest.chars().next() {
        let step;
        if c == '\n' {
            line += 1;
            step = 1;
        } else if c.is_whitespace() || c == '\u{feff}' {
            step = c.len_utf8();
        } else if rest.starts_with("//") {
            step = rest.find('\n').unwrap_or(rest.len());
        } else if let Some(inside) = rest.strip_prefix("/*") {
            let end = inside
                .find("*/")
                .ok_or(format!("the comment on line {line} has no end"))?;
            line += inside[..end].matches('\n').count();
            step = end + 4;
        } else if c == '#' {
            step = rest.find('\n').unwrap_or(rest.len());
            found.push((Token::Order(rest[..step].trim().to_lowercase()), line));
        } else if c == '"' {
            let mut text = String::new();
            let mut letters = rest.char_indices().skip(1);
            let from = line;
            step = loop {
                match letters.next() {
                    None => return Err(format!("the text on line {from} has no end")),
                    Some((at, '"')) => break at + 1,
                    Some((_, '\\')) => {
                        if let Some((_, next)) = letters.next() {
                            line += usize::from(next == '\n');
                            text.push(if next == 'n' { ' ' } else { next });
                        }
                    }
                    Some((_, other)) => {
                        line += usize::from(other == '\n');
                        text.push(other);
                    }
                }
            };
            found.push((Token::Text(text), from));
        } else if c.is_ascii_digit()
            || c == '.' && rest[1..].starts_with(|c: char| c.is_ascii_digit())
        {
            step = rest
                .find(|c: char| !c.is_ascii_digit() && c != '.')
                .unwrap_or(rest.len());
            let number = rest[..step]
                .parse()
                .map_err(|_| format!("{} on line {line} is not a number", &rest[..step]))?;
            found.push((Token::Number(number), line));
        } else if c.is_alphabetic() || c == '_' {
            step = rest
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(rest.len());
            found.push((Token::Word(rest[..step].to_owned()), line));
        } else if let Some(sign) = SIGNS.iter().find(|sign| rest.starts_with(**sign)) {
            step = sign.len();
            found.push((Token::Sign(sign), line));
        } else {
            return Err(format!("line {line} has a {c} where it can't be read"));
        }
        rest = &rest[step..];
    }
    Ok(found)
}

pub fn read(source: &str) -> Read<(Vec<Stmt>, usize)> {
    let mut parser = Parser {
        tokens: tokens(source)?,
        at: 0,
        count: 0,
        depth: 0,
    };
    let mut whole = Vec::new();
    while parser.at < parser.tokens.len() {
        whole.push(parser.statement()?);
    }
    Ok((whole, parser.count))
}

struct Parser {
    tokens: Vec<(Token, usize)>,
    at: usize,
    count: usize,
    depth: u32,
}

/// How tightly the signs between two values hold, and what they are here.
fn between(token: &Token) -> Option<(u8, &'static str)> {
    Some(match token {
        Token::Word(word) if word.eq_ignore_ascii_case("or") => (1, "or"),
        Token::Word(word) if word.eq_ignore_ascii_case("and") => (2, "and"),
        Token::Sign("||") => (1, "or"),
        Token::Sign("&&") => (2, "and"),
        Token::Sign("|") => (4, "|"),
        Token::Sign("&") => (5, "&"),
        Token::Sign(sign @ ("==" | "!=")) => (6, sign),
        Token::Sign(sign @ ("<" | ">" | "<=" | ">=")) => (7, sign),
        Token::Sign(sign @ ("+" | "-")) => (8, sign),
        Token::Sign(sign @ ("*" | "/" | "%" | "@")) => (9, sign),
        Token::Sign("^") => (11, "^"),
        _ => return None,
    })
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at).map(|own| &own.0)
    }

    fn line(&self) -> usize {
        let own = self.tokens.get(self.at).or_else(|| self.tokens.last());
        own.map_or(1, |own| own.1)
    }

    /// The line of what was read last.
    fn before(&self) -> usize {
        self.tokens.get(self.at.max(1) - 1).map_or(1, |own| own.1)
    }

    fn sign(&mut self, sign: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Sign(own)) if *own == sign);
        self.at += usize::from(found);
        found
    }

    fn must(&mut self, sign: &str) -> Read<()> {
        if self.sign(sign) {
            return Ok(());
        }
        Err(format!("there should be a {sign} on line {}", self.line()))
    }

    fn word(&mut self, word: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Word(own)) if own.eq_ignore_ascii_case(word));
        self.at += usize::from(found);
        found
    }

    fn any_word(&mut self) -> Read<String> {
        let Some(Token::Word(own)) = self.peek() else {
            return Err(format!("there should be a name on line {}", self.line()));
        };
        let own = own.clone();
        self.at += 1;
        Ok(own)
    }

    fn deeper<T>(&mut self, work: impl FnOnce(&mut Self) -> Read<T>) -> Read<T> {
        if self.depth == DEEPEST {
            return Err(format!(
                "line {} has too many brackets inside each other",
                self.line()
            ));
        }
        self.depth += 1;
        let done = work(self);
        self.depth -= 1;
        done
    }

    fn statement(&mut self) -> Read<Stmt> {
        self.deeper(|parser| {
            let first = parser.line();
            let id = parser.count;
            parser.count += 1;
            let does = parser.does()?;
            Ok(Stmt {
                id,
                first,
                last: match &does {
                    // What is inside has lines of its own.
                    Does::If(_, then, _) => then
                        .first()
                        .map_or(parser.before(), |own| (own.first - 1).max(first)),
                    Does::For(.., inside) => inside
                        .first()
                        .map_or(parser.before(), |own| (own.first - 1).max(first)),
                    Does::Function(..) => first,
                    _ => parser.before(),
                },
                depth: parser.depth,
                does,
            })
        })
    }

    fn does(&mut self) -> Read<Does> {
        if let Some(Token::Order(order)) = self.peek() {
            let does = if order.starts_with("#include") {
                Does::Include
            } else {
                Does::Nothing
            };
            self.at += 1;
            return Ok(does);
        }
        if self.sign(";") {
            return Ok(Does::Nothing);
        }
        if matches!(self.peek(), Some(Token::Sign("{"))) {
            // A block by itself does what is in it.
            let inside = self.block()?;
            return Ok(Does::If(Node::Number(1.0), inside, Vec::new()));
        }
        if self.word("if") {
            self.must("(")?;
            let when = self.value(0)?;
            self.must(")")?;
            let then = self.block()?;
            let otherwise = if self.word("else") {
                self.block()?
            } else {
                Vec::new()
            };
            return Ok(Does::If(when, then, otherwise));
        }
        if self.word("function") || self.word("procedure") {
            let own = self.any_word()?;
            self.must("(")?;
            let mut inputs = Vec::new();
            while !self.sign(")") {
                inputs.push(self.any_word()?);
                self.sign(",");
            }
            return Ok(Does::Function(own, inputs, self.block()?));
        }
        if self.word("return") {
            if self.sign(";") {
                return Ok(Does::Return(None));
            }
            let value = self.value(0)?;
            self.sign(";");
            return Ok(Does::Return(Some(value)));
        }
        let is_local = self.word("local");
        if is_local || self.word("global") {
            let mut names = vec![self.any_word()?];
            while self.sign(",") {
                names.push(self.any_word()?);
            }
            self.sign(";");
            return Ok(if is_local {
                Does::Local(names)
            } else {
                Does::Nothing
            });
        }
        for (word, does) in [("break", Does::Break), ("continue", Does::Continue)] {
            if self.word(word) {
                self.sign(";");
                return Ok(does);
            }
        }
        let from = self.at;
        let count = self.count;
        if self.word("for") {
            if let Ok(does) = self.looped_over() {
                return Ok(does);
            }
            // A part of it can't be read; what it changes still can.
            (self.at, self.count) = (from, count);
        }
        if self.word("for") || self.word("while") || self.word("switch") {
            self.skip_brackets("(", ")")?;
            self.skip_statement()?;
            return Ok(self.looped(from));
        }
        if self.word("do") {
            self.skip_statement()?;
            if self.word("while") {
                self.skip_brackets("(", ")")?;
            }
            self.sign(";");
            return Ok(self.looped(from));
        }
        let value = self.value(0)?;
        if !self.sign(";") && self.at < self.tokens.len() {
            return Err(format!("there should be a ; on line {}", self.before()));
        }
        Ok(Does::Value(value))
    }

    fn looped_over(&mut self) -> Read<Does> {
        self.must("(")?;
        let mut part = |end: &str| {
            if self.sign(end) {
                return Ok(None);
            }
            let node = self.value(0)?;
            self.must(end)?;
            Ok::<_, String>(Some(node))
        };
        let (first, still, after) = (part(";")?, part(";")?, part(")")?);
        Ok(Does::For(first, still, after, self.block()?))
    }

    fn block(&mut self) -> Read<Vec<Stmt>> {
        if !self.sign("{") {
            return Ok(vec![self.statement()?]);
        }
        let mut inside = Vec::new();
        while !self.sign("}") {
            if self.at >= self.tokens.len() {
                return Err("a { has no }".to_owned());
            }
            inside.push(self.statement()?);
        }
        Ok(inside)
    }

    fn skip_brackets(&mut self, open: &str, close: &str) -> Read<()> {
        self.must(open)?;
        let mut depth = 1;
        while depth > 0 {
            if self.sign(open) {
                depth += 1;
            } else if self.sign(close) {
                depth -= 1;
            } else if self.at >= self.tokens.len() {
                return Err(format!("a {open} has no {close}"));
            } else {
                self.at += 1;
            }
        }
        Ok(())
    }

    /// Passes over the body of a loop.
    fn skip_statement(&mut self) -> Read<()> {
        if matches!(self.peek(), Some(Token::Sign("{"))) {
            return self.skip_brackets("{", "}");
        }
        self.deeper(|parser| {
            if parser.word("if") || parser.word("for") || parser.word("while") {
                parser.skip_brackets("(", ")")?;
                parser.skip_statement()?;
                if parser.word("else") {
                    parser.skip_statement()?;
                }
                return Ok(());
            }
            while !parser.sign(";") {
                if parser.at >= parser.tokens.len() {
                    return Err("a loop has no end".to_owned());
                }
                parser.at += 1;
            }
            Ok(())
        })
    }

    /// What the loop from here to where the reader is now changes.
    fn looped(&self, from: usize) -> Does {
        let own = &self.tokens[from..self.at];
        let mut names: Vec<String> = Vec::new();
        let mut is_outside = false;
        for (index, (token, _)) in own.iter().enumerate() {
            is_outside |= *token == Token::Sign(".");
            let Token::Word(word) = token else { continue };
            let mut next = index + 1;
            while own.get(next).map(|own| &own.0) == Some(&Token::Sign("[")) {
                let mut depth = 0;
                while let Some((token, _)) = own.get(next) {
                    next += 1;
                    match token {
                        Token::Sign("[") => depth += 1,
                        Token::Sign("]") => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 {
                        break;
                    }
                }
            }
            let gives = |token: Option<&(Token, usize)>| {
                matches!(
                    token,
                    Some((
                        Token::Sign(
                            "=" | "++" | "--" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|="
                        ),
                        _
                    ))
                )
            };
            let earlier = index.checked_sub(1).and_then(|index| own.get(index));
            let is_stepped = matches!(earlier, Some((Token::Sign("++" | "--"), _)));
            if gives(own.get(next)) || is_stepped {
                names.push(word.clone());
            }
        }
        Does::Loop(names, is_outside)
    }

    /// A value whose signs hold at least this tightly.
    fn value(&mut self, tight: u8) -> Read<Node> {
        self.deeper(|parser| parser.value_inside(tight))
    }

    fn value_inside(&mut self, tight: u8) -> Read<Node> {
        let mut left = if self.word("not") || self.sign("!") {
            Node::Before("not", Box::new(self.value(4)?))
        } else if self.sign("-") {
            Node::Before("-", Box::new(self.value(11)?))
        } else if self.sign("+") {
            self.value(11)?
        } else {
            self.one()?
        };
        while let Some((own, sign)) = self.peek().and_then(between) {
            if own < tight {
                break;
            }
            self.at += 1;
            let right = self.value(own + 1)?;
            left = Node::Between(sign, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn one(&mut self) -> Read<Node> {
        let line = self.line();
        let Some(token) = self.peek().cloned() else {
            return Err("the formula ends in the middle of a line".to_owned());
        };
        self.at += 1;
        let mut node = match token {
            Token::Number(number) => Node::Number(number),
            Token::Text(text) => Node::Text(text),
            Token::Sign("(") => {
                let inside = self.value(0)?;
                self.must(")")?;
                inside
            }
            Token::Sign(sign @ ("++" | "--")) => {
                let own = self.any_word()?;
                return Ok(stepped(own, sign));
            }
            Token::Word(own) => {
                if self.sign("(") {
                    let mut inputs = Vec::new();
                    while !self.sign(")") {
                        inputs.push(self.value(0)?);
                        if !self.sign(",") {
                            self.must(")")?;
                            break;
                        }
                    }
                    Node::Call(own, inputs)
                } else {
                    Node::Name(own)
                }
            }
            _ => return Err(format!("line {line} can't be read")),
        };
        loop {
            if self.sign("[") {
                let at = Box::new(self.value(0)?);
                self.must("]")?;
                let Node::Name(own) = &node else {
                    node = Node::One(Box::new(node), at);
                    continue;
                };
                if self.sign("=") {
                    let value = Box::new(self.value(0)?);
                    return Ok(Node::GiveOne(own.clone(), at, value));
                }
                let now = Node::One(Box::new(node.clone()), at.clone());
                if let Some((sign, by)) = self.changed_by()? {
                    let sum = Node::Between(sign, Box::new(now), Box::new(by));
                    return Ok(Node::GiveOne(own.clone(), at, Box::new(sum)));
                }
                node = now;
            } else if self.sign(".") {
                self.any_word()?;
                if matches!(self.peek(), Some(Token::Sign("("))) {
                    self.skip_brackets("(", ")")?;
                }
                if self.sign("=") {
                    self.value(0)?;
                }
                node = Node::Outside;
            } else {
                break;
            }
        }
        let Node::Name(own) = node else {
            return Ok(node);
        };
        if self.sign("=") {
            return Ok(Node::Give(own, Box::new(self.value(0)?)));
        }
        if let Some((sign, by)) = self.changed_by()? {
            let sum = Node::Between(sign, Box::new(Node::Name(own.clone())), Box::new(by));
            return Ok(Node::Give(own, Box::new(sum)));
        }
        Ok(Node::Name(own))
    }

    /// `+=` and the like, or `++`: the sign, and by how much.
    fn changed_by(&mut self) -> Read<Option<(&'static str, Node)>> {
        for (sign, plain) in [
            ("+=", "+"),
            ("-=", "-"),
            ("*=", "*"),
            ("/=", "/"),
            ("%=", "%"),
            ("&=", "&"),
            ("|=", "|"),
        ] {
            if self.sign(sign) {
                return Ok(Some((plain, self.value(0)?)));
            }
        }
        for (sign, plain) in [("++", "+"), ("--", "-")] {
            if self.sign(sign) {
                return Ok(Some((plain, Node::Number(1.0))));
            }
        }
        Ok(None)
    }
}

fn stepped(own: String, sign: &str) -> Node {
    let sign = if sign == "++" { "+" } else { "-" };
    let sum = Node::Between(
        sign,
        Box::new(Node::Name(own.clone())),
        Box::new(Node::Number(1.0)),
    );
    Node::Give(own, Box::new(sum))
}
