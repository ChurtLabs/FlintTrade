//! `{{references}}` and the arithmetic of a math node.

use flinttrade_strategy::file::{Expr, MathOp};

use super::Read;
use crate::pine::value::{call, math, num};

/// The path of a field that is one whole `{{path}}`.
pub fn reference(text: &str) -> Option<&str> {
    let path = text.trim().strip_prefix("{{")?.strip_suffix("}}")?;
    (!path.contains("{{") && !path.contains("}}")).then_some(path.trim())
}

/// Reads arithmetic over numbers and references.
pub fn arithmetic(text: &str, resolve: &mut dyn FnMut(&str) -> Read<Expr>) -> Read<Expr> {
    let mut reader = Arithmetic {
        rest: text,
        depth: 0,
        resolve,
    };
    let value = reader.sum()?;
    if reader.rest.trim().is_empty() {
        Ok(value)
    } else {
        Err(format!("this arithmetic can't be read: {text}"))
    }
}

struct Arithmetic<'a> {
    rest: &'a str,
    depth: u32,
    resolve: &'a mut dyn FnMut(&str) -> Read<Expr>,
}

impl Arithmetic<'_> {
    fn take(&mut self, word: &str) -> bool {
        self.rest = self.rest.trim_start();
        if let Some(rest) = self.rest.strip_prefix(word) {
            self.rest = rest;
            return true;
        }
        false
    }

    fn sum(&mut self) -> Read<Expr> {
        self.depth += 1;
        if self.depth > 50 {
            return Err("this arithmetic is nested too deeply".to_owned());
        }
        let mut left = self.product()?;
        loop {
            let op = if self.take("+") {
                MathOp::Add
            } else if self.take("-") {
                MathOp::Subtract
            } else {
                self.depth -= 1;
                return Ok(left);
            };
            left = math(op, left, self.product()?);
        }
    }

    fn product(&mut self) -> Read<Expr> {
        let mut left = self.signed()?;
        loop {
            let op = if self.take("*") {
                MathOp::Multiply
            } else if self.rest.starts_with("//") {
                return Err("// is not arithmetic OpenAlgo knows".to_owned());
            } else if self.take("/") {
                MathOp::Divide
            } else if self.take("%") {
                MathOp::Remainder
            } else {
                return Ok(left);
            };
            left = math(op, left, self.signed()?);
        }
    }

    fn signed(&mut self) -> Read<Expr> {
        let mut is_minus = false;
        loop {
            if self.take("-") {
                is_minus = !is_minus;
            } else if !self.take("+") {
                break;
            }
        }
        let value = self.power()?;
        Ok(if is_minus {
            Expr::Minus(Box::new(value))
        } else {
            value
        })
    }

    fn power(&mut self) -> Read<Expr> {
        let base = self.one()?;
        if !self.take("**") {
            return Ok(base);
        }
        self.depth += 1;
        if self.depth > 50 {
            return Err("this arithmetic is nested too deeply".to_owned());
        }
        let exponent = self.signed()?;
        self.depth -= 1;
        Ok(call("power", [base, exponent]))
    }

    fn one(&mut self) -> Read<Expr> {
        if self.take("{{") {
            let (path, rest) = self.rest.split_once("}}").ok_or("a {{ is never closed")?;
            self.rest = rest;
            return (self.resolve)(path.trim());
        }
        let is_floor = self.take("floor");
        if self.take("(") {
            let value = self.sum()?;
            if !self.take(")") {
                return Err("a bracket is never closed".to_owned());
            }
            return Ok(if is_floor {
                call("floor", [value])
            } else {
                value
            });
        }
        let end = self
            .rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(self.rest.len());
        let (digits, rest) = self.rest.split_at(end);
        let number = digits
            .parse()
            .map_err(|_| format!("this arithmetic can't be read at {:?}", self.rest))?;
        self.rest = rest;
        Ok(num(number))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::position::plain;
    use crate::pine::value::name;
    use flinttrade_strategy::file::StrategyFile;

    fn code(text: &str) -> String {
        let mut resolve = |path: &str| match path {
            "a.b" => Ok(name("close")),
            _ => Err(format!("no {path}")),
        };
        match arithmetic(text, &mut resolve) {
            Err(problem) => problem,
            Ok(value) => {
                let candle = flinttrade_strategy::file::CandleSize::Minutes(5);
                let mut file = StrategyFile::new("t", candle);
                file.calculations
                    .push(flinttrade_strategy::file::Calculation {
                        name: "x".to_owned(),
                        comment: None,
                        larger: None,
                        value,
                    });
                let code = flinttrade_strategy::code::write(&file);
                let line = code.lines().find_map(|line| line.strip_prefix("x = "));
                line.unwrap().to_owned()
            }
        }
    }

    #[test]
    fn arithmetic_binds_as_in_openalgo() {
        assert_eq!(code("1 + {{a.b}} * 2"), "1 + close * 2");
        assert_eq!(code("({{ a.b }} - 1) / 2 - 3"), "(close - 1) / 2 - 3");
        assert_eq!(code("{{a.b}} - ({{a.b}} - 2)"), "close - (close - 2)");
        assert_eq!(code("{{a.b}} % 5"), "close % 5");
        assert_eq!(code("{{x}} + 1"), "no x");
        assert_eq!(code("1 +"), "this arithmetic can't be read at \"\"");
        assert!(code("2 $ 3").contains("can't be read"));
        assert!(code(&"(".repeat(200)).contains("too deeply"));
        let mut none = |_: &str| Err(String::new());
        assert_eq!(plain(&arithmetic("-5", &mut none).unwrap()), Some(-5.0));
    }

    #[test]
    fn only_a_whole_reference_is_one() {
        assert_eq!(reference(" {{ a.b }} "), Some("a.b"));
        assert_eq!(reference("{{a}}{{b}}"), None);
        assert_eq!(reference("a {{b}}"), None);
    }
}
