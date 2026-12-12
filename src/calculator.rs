//! A bounded arithmetic parser. No scripts, shell commands, or network requests.
#[derive(Clone, Debug, PartialEq)]
pub enum Calculation {
    Answer(String),
    Error(&'static str),
    Pending,
}

// Keep decimal input and intermediate fractions exact. Only round the final
// display value, so expressions like (1/3)*3 and 0.3-0.2-0.1 behave naturally.
#[derive(Clone, Copy)]
struct Number(i128, i128);
const LARGE: &str = "Number out of range";
const ZERO: &str = "Cannot divide by zero";
type Value = Result<Number, &'static str>;

impl Number {
    fn new(mut n: i128, mut d: i128) -> Value {
        if d == 0 {
            return Err(ZERO);
        }
        if d == i128::MIN || n == i128::MIN {
            return Err(LARGE);
        }
        if d < 0 {
            n = -n;
            d = -d;
        }
        let (mut a, mut b) = (n.abs(), d);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Ok(Self(n / a, d / a))
    }

    fn apply(self, op: u8, rhs: Self) -> Value {
        let Self(a, b) = self;
        let Self(c, d) = rhs;
        let mul = |x: i128, y: i128| x.checked_mul(y).ok_or(LARGE);
        match op {
            b'+' | b'-' => {
                let x = mul(a, d)?;
                let y = mul(c, b)?;
                let n = if op == b'+' {
                    x.checked_add(y)
                } else {
                    x.checked_sub(y)
                };
                Self::new(n.ok_or(LARGE)?, mul(b, d)?)
            }
            b'*' => Self::new(mul(a, c)?, mul(b, d)?),
            b'/' => Self::new(mul(a, d)?, mul(b, c)?),
            b'^' => {
                if d != 1 {
                    return Err("Use a whole number for the exponent");
                }
                let exp = u32::try_from(c.abs()).map_err(|_| LARGE)?;
                let x = a.checked_pow(exp).ok_or(LARGE)?;
                let y = b.checked_pow(exp).ok_or(LARGE)?;
                if c < 0 {
                    Self::new(y, x)
                } else {
                    Self::new(x, y)
                }
            }
            _ => unreachable!(),
        }
    }

    fn display(self) -> String {
        if self.1 == 1 {
            return self.0.to_string();
        }
        let v = self.0 as f64 / self.1 as f64;
        let scientific = format!("{v:.14e}");
        let (digits, exp) = scientific.split_once('e').unwrap();
        let exponent = exp.parse::<i32>().unwrap();
        if !(-8..15).contains(&exponent) {
            return format!(
                "{}e{exp}",
                digits.trim_end_matches('0').trim_end_matches('.')
            );
        }
        let decimals = (14 - exponent) as usize;
        let text = format!("{v:.decimals$}");
        if decimals == 0 {
            text
        } else {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        }
    }
}

struct Parser<'a> {
    rest: &'a [u8],
    operation: bool,
}

impl Parser<'_> {
    fn peek(&mut self) -> Option<u8> {
        self.rest = self.rest.trim_ascii_start();
        self.rest.first().copied()
    }

    fn number(&mut self) -> Option<Value> {
        let mut n = Some(0i128);
        let mut d = Some(1i128);
        let (mut dot, mut digit) = (false, false);
        while let Some(&c) = self.rest.first() {
            if c == b'.' && !dot {
                dot = true;
            } else if c.is_ascii_digit() {
                digit = true;
                n = n.and_then(|n| n.checked_mul(10)?.checked_add((c - b'0') as i128));
                if dot {
                    d = d.and_then(|d| d.checked_mul(10));
                }
            } else {
                break;
            }
            self.rest = &self.rest[1..];
        }
        digit.then(|| match (n, d) {
            (Some(n), Some(d)) => Number::new(n, d),
            _ => Err(LARGE),
        })
    }

    // Parse syntax even after an arithmetic error so "1/0.txt" remains a file query.
    fn expr(&mut self, min: u8, depth: u8) -> Option<Value> {
        if depth > 48 {
            return None;
        }
        let mut lhs = match self.peek()? {
            sign @ (b'+' | b'-') => {
                self.rest = &self.rest[1..];
                self.expr(5, depth + 1)?
                    .map(|Number(n, d)| Number(if sign == b'-' { -n } else { n }, d))
            }
            b'(' => {
                self.rest = &self.rest[1..];
                let inner = self.expr(0, depth + 1)?;
                if self.peek() != Some(b')') {
                    return None;
                }
                self.rest = &self.rest[1..];
                inner
            }
            _ => self.number()?,
        };
        while let Some(op) = self.peek() {
            let (left, right) = match op {
                b'+' | b'-' => (1, 2),
                b'*' | b'/' => (3, 4),
                b'^' => (6, 5),
                b'%' => (7, 8),
                _ => break,
            };
            if left < min {
                break;
            }
            self.operation = true;
            self.rest = &self.rest[1..];
            if op == b'%' {
                lhs = lhs.and_then(|v| v.apply(b'/', Number(100, 1)));
            } else {
                let rhs = self.expr(right, depth + 1)?;
                lhs = lhs.and_then(|v| rhs.and_then(|r| v.apply(op, r)));
            }
        }
        Some(lhs)
    }
}

pub fn calculate(input: &str) -> Option<Calculation> {
    let input = input.trim();
    if !matches!(
        input.chars().next()?,
        '0'..='9' | '.' | '+' | '-' | '−' | '(' | '='
    ) {
        return None;
    }
    let text = input
        .to_ascii_lowercase()
        .replace("divided by", "/")
        .replace("multiplied by", "*")
        .replace("times", "*")
        .replace("plus", "+")
        .replace("minus", "-")
        .replace('÷', "/")
        .replace(['×', 'x'], "*")
        .replace('−', "-");
    let s = text.strip_prefix('=').unwrap_or(&text).trim();
    let s = s.strip_suffix('=').unwrap_or(s).trim();
    if !s.bytes().any(|b| b.is_ascii_digit())
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_whitespace() || b".+-*/^%()".contains(&b))
    {
        return None;
    }
    let mut p = Parser {
        rest: s.as_bytes(),
        operation: false,
    };
    let value = p.expr(0, 0);
    if !p.operation {
        return None;
    }
    match value {
        Some(Ok(n)) if p.rest.is_empty() => Some(Calculation::Answer(n.display())),
        Some(Err(err)) if p.rest.is_empty() => Some(Calculation::Error(err)),
        None if p.rest.is_empty() => Some(Calculation::Pending),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Calculation::*, calculate};

    #[test]
    fn accepts_typed_and_pasted_division() {
        for expression in ["29/5", "29 ÷ 5", "29 divided by 5", "=29 / 5", "29 / 5 ="] {
            assert_eq!(calculate(expression), Some(Answer("5.8".into())));
        }
    }
    #[test]
    fn arithmetic() {
        for (q, expected) in [
            ("1+2*3", "7"),
            ("(-1 + 2) × 3", "3"),
            ("4 x 2", "8"),
            ("-.5*8", "-4"),
            ("0.1+0.2", "0.3"),
            ("0.3-0.2-0.1", "0"),
            ("1/3*3", "1"),
            ("1/3", "0.333333333333333"),
            ("200*15%", "30"),
            ("2^3^2", "512"),
            ("-2^2", "-4"),
            ("2^-2", "0.25"),
            ("0.00000001/10", "1e-9"),
            ("10000000000000000+1", "10000000000000001"),
        ] {
            assert_eq!(calculate(q), Some(Answer(expected.into())), "{q}");
        }
    }
    #[test]
    fn leaves_search_queries_alone() {
        for q in [
            "",
            "29",
            "2026",
            "7zip",
            "123.pdf",
            "1/0.txt",
            "2026-12-report",
            "C:/2026/12",
            "1+2foo",
            "4..2+1",
            "1 2+3",
        ] {
            assert_eq!(calculate(q), None, "{q}");
        }
    }
    #[test]
    fn handles_incomplete_or_unsafe_input() {
        assert_eq!(calculate("29 / "), Some(Pending));
        assert_eq!(calculate("1/(5-5)"), Some(Error("Cannot divide by zero")));
        assert_eq!(calculate("2^999999"), Some(Error("Number out of range")));
        assert_eq!(calculate(&format!("{}1+1", "(".repeat(500))), None);
    }
}
