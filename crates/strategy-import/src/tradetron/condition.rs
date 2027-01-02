//! The questions of a Tradetron strategy, as its export writes them:
//! `( tt_Time ( 'NSE' ) >= tt_Number ( '930' ) ) and …`.

use flinttrade_strategy::file::CompareOp;

use crate::legs::Read;

/// A question or a value, before it means anything.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Number(f64),
    Text(String),
    Call(String, Vec<Node>),
    /// `+`, `-`, `*` or `/`.
    Math(char, Box<Node>, Box<Node>),
    Compare(CompareOp, Box<Node>, Box<Node>),
    All(Vec<Node>),
    Any(Vec<Node>),
    Not(Box<Node>),
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Text(String),
    Word(String),
    Sign(&'static str),
}

const SIGNS: &[&str] = &[
    ">=", "<=", "==", "!=", ">", "<", "(", ")", ",", "+", "-", "*", "/",
];

fn tokens(text: &str) -> Read<Vec<Token>> {
    let mut found = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let length =
            |is_part: fn(char) -> bool| rest.find(|c: char| !is_part(c)).unwrap_or(rest.len());
        let used = if matches!(first, '\'' | '"') {
            let end = rest[1..].find(first).ok_or("a text in it has no end")?;
            found.push(Token::Text(rest[1..=end].to_owned()));
            end + 2
        } else if first.is_ascii_digit() {
            let end = length(|c| c.is_ascii_digit() || c == '.');
            let number = rest[..end].parse();
            found.push(Token::Number(
                number.map_err(|_| format!("{} is no number", &rest[..end]))?,
            ));
            end
        } else if first.is_ascii_alphabetic() || first == '_' {
            let end = length(|c| c.is_ascii_alphanumeric() || c == '_');
            found.push(Token::Word(rest[..end].to_owned()));
            end
        } else if let Some(sign) = SIGNS.iter().find(|sign| rest.starts_with(**sign)) {
            found.push(Token::Sign(sign));
            sign.len()
        } else {
            return Err(format!("{first} in it isn't known"));
        };
        rest = rest[used..].trim_start();
    }
    Ok(found)
}

/// Reads the text of a question or a value.
pub fn read(text: &str) -> Read<Node> {
    let mut parser = Parser {
        tokens: tokens(text)?,
        at: 0,
        depth: 0,
    };
    let node = parser.any()?;
    if parser.at < parser.tokens.len() {
        return Err("something in it is left over".to_owned());
    }
    Ok(node)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn sign(&mut self, wanted: &str) -> bool {
        let is = matches!(self.tokens.get(self.at), Some(Token::Sign(sign)) if *sign == wanted);
        self.at += usize::from(is);
        is
    }

    fn word(&mut self, wanted: &str) -> bool {
        let is = matches!(self.tokens.get(self.at), Some(Token::Word(word)) if word.eq_ignore_ascii_case(wanted));
        self.at += usize::from(is);
        is
    }

    fn any(&mut self) -> Read<Node> {
        let mut parts = vec![self.all()?];
        while self.word("or") {
            parts.push(self.all()?);
        }
        Ok(one(parts, Node::Any))
    }

    fn all(&mut self) -> Read<Node> {
        let mut parts = vec![self.compared()?];
        while self.word("and") {
            parts.push(self.compared()?);
        }
        Ok(one(parts, Node::All))
    }

    fn compared(&mut self) -> Read<Node> {
        if self.word("not") {
            self.deeper()?;
            return Ok(Node::Not(Box::new(self.compared()?)));
        }
        let left = self.sum()?;
        let op = [
            (">=", CompareOp::AtLeast),
            ("<=", CompareOp::AtMost),
            ("==", CompareOp::Equal),
            ("!=", CompareOp::NotEqual),
            (">", CompareOp::Above),
            ("<", CompareOp::Below),
        ]
        .into_iter()
        .find(|(sign, _)| self.sign(sign));
        Ok(match op {
            Some((_, op)) => Node::Compare(op, Box::new(left), Box::new(self.sum()?)),
            None => left,
        })
    }

    fn sum(&mut self) -> Read<Node> {
        let mut left = self.product()?;
        while let Some(op) = ['+', '-'].into_iter().find(|op| self.sign(&op.to_string())) {
            self.deeper()?;
            left = Node::Math(op, Box::new(left), Box::new(self.product()?));
        }
        Ok(left)
    }

    fn product(&mut self) -> Read<Node> {
        let mut left = self.single()?;
        while let Some(op) = ['*', '/'].into_iter().find(|op| self.sign(&op.to_string())) {
            self.deeper()?;
            left = Node::Math(op, Box::new(left), Box::new(self.single()?));
        }
        Ok(left)
    }

    /// A text of any length must not use up the stack.
    fn deeper(&mut self) -> Read<()> {
        self.depth += 1;
        if self.depth > 100 {
            return Err("it is too deep to read".to_owned());
        }
        Ok(())
    }

    fn single(&mut self) -> Read<Node> {
        self.deeper()?;
        let node = self.part()?;
        self.depth -= 1;
        Ok(node)
    }

    fn part(&mut self) -> Read<Node> {
        if self.sign("(") {
            let inner = self.any()?;
            return if self.sign(")") {
                Ok(inner)
            } else {
                Err("a bracket in it has no end".to_owned())
            };
        }
        if self.sign("-") {
            return Ok(match self.single()? {
                Node::Number(number) => Node::Number(-number),
                other => Node::Math('-', Box::new(Node::Number(0.0)), Box::new(other)),
            });
        }
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        match token {
            Some(Token::Number(number)) => Ok(Node::Number(number)),
            Some(Token::Text(text)) => Ok(Node::Text(text)),
            Some(Token::Word(word)) => {
                let mut inputs = Vec::new();
                if self.sign("(") && !self.sign(")") {
                    loop {
                        inputs.push(self.any()?);
                        if self.sign(")") {
                            break;
                        }
                        if !self.sign(",") {
                            return Err("a bracket in it has no end".to_owned());
                        }
                    }
                }
                Ok(Node::Call(word, inputs))
            }
            _ => Err("it ends too soon, or a value is missing".to_owned()),
        }
    }
}

fn one(mut parts: Vec<Node>, many: fn(Vec<Node>) -> Node) -> Node {
    if parts.len() == 1 {
        parts.remove(0)
    } else {
        many(parts)
    }
}
