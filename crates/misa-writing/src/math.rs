//! Decides the value of a typed arithmetic expression, whether a text is one,
//! and how the result is written.

const MAX_CHARS: usize = 200;
const MAX_NESTING: usize = 50;

struct Parser {
    chars: Vec<char>,
    at: usize,
    nesting: usize,
}

impl Parser {
    fn peek(&mut self) -> Option<char> {
        while self.chars.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
        self.chars.get(self.at).copied()
    }

    fn nested<T>(&mut self, parse: impl FnOnce(&mut Self) -> Result<T, String>) -> Result<T, String> {
        if self.nesting >= MAX_NESTING {
            return Err("The expression is nested too deeply".into());
        }
        self.nesting += 1;
        let result = parse(self);
        self.nesting -= 1;
        result
    }

    fn sum(&mut self) -> Result<f64, String> {
        let mut value = self.product()?;
        loop {
            let operator = match self.peek() {
                Some(c @ ('+' | '-')) => c,
                _ => return Ok(value),
            };
            self.at += 1;
            let right = self.product()?;
            value = finite(if operator == '+' { value + right } else { value - right })?;
        }
    }

    fn product(&mut self) -> Result<f64, String> {
        let mut value = self.signed()?;
        loop {
            let operator = match self.peek() {
                Some(c @ ('*' | 'x' | '×' | '/' | '÷' | '%')) => c,
                _ => return Ok(value),
            };
            self.at += 1;
            let right = self.signed()?;
            value = match operator {
                '*' | 'x' | '×' => finite(value * right)?,
                _ if right == 0.0 => return Err("Cannot divide by zero".into()),
                '%' => finite(value % right)?,
                _ => finite(value / right)?,
            };
        }
    }

    // The sign binds looser than "^", so "-2^2" is -(2^2).
    fn signed(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(sign @ ('-' | '+')) => {
                self.at += 1;
                let value = self.nested(Self::signed)?;
                Ok(if sign == '-' { -value } else { value })
            }
            _ => self.power(),
        }
    }

    fn power(&mut self) -> Result<f64, String> {
        let base = self.primary()?;
        if self.peek() != Some('^') {
            return Ok(base);
        }
        self.at += 1;
        let exponent = self.nested(Self::signed)?;
        finite(base.powf(exponent))
    }

    fn primary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some('(') => {
                self.at += 1;
                let value = self.nested(Self::sum)?;
                if self.peek() != Some(')') {
                    return Err("A closing bracket is missing".into());
                }
                self.at += 1;
                Ok(value)
            }
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(),
            Some(c) => Err(format!("Unexpected '{c}'")),
            None => Err("The expression is incomplete".into()),
        }
    }

    fn number(&mut self) -> Result<f64, String> {
        let mut digits = String::new();
        let mut seen_point = false;
        while let Some(&c) = self.chars.get(self.at) {
            let next_is_digit = self.chars.get(self.at + 1).is_some_and(char::is_ascii_digit);
            if c.is_ascii_digit() {
                digits.push(c);
            } else if c == '.' && !seen_point {
                seen_point = true;
                digits.push(c);
            } else if c == ',' && !seen_point && digits.ends_with(|d: char| d.is_ascii_digit()) && next_is_digit {
                // A thousands separator: skipped, never stored.
            } else {
                break;
            }
            self.at += 1;
        }
        match digits.parse::<f64>() {
            Ok(value) if digits != "." => finite(value),
            _ => Err("A number is missing its digits".into()),
        }
    }
}

fn finite(value: f64) -> Result<f64, String> {
    if value.is_nan() {
        Err("The result is not a number".into())
    } else if value.is_infinite() {
        Err("The result is too large".into())
    } else {
        Ok(value)
    }
}

pub fn eval(expr: &str) -> Result<f64, String> {
    if expr.trim().is_empty() {
        return Err("Nothing to calculate".into());
    }
    let chars: Vec<char> = expr.chars().take(MAX_CHARS + 1).collect();
    if chars.len() > MAX_CHARS {
        return Err(format!("The expression is over {MAX_CHARS} characters"));
    }
    let mut parser = Parser { chars, at: 0, nesting: 0 };
    let value = parser.sum()?;
    match parser.peek() {
        None => Ok(value),
        Some(c) => Err(format!("Unexpected '{c}'")),
    }
}

fn is_operator(c: char) -> bool {
    matches!(c, '+' | '-' | '*' | '/' | '%' | '^' | 'x' | '×' | '÷')
}

pub fn looks_like_math(text: &str) -> bool {
    let mut has_digit = false;
    let mut has_operator = false;
    for (index, c) in text.chars().enumerate() {
        if index >= MAX_CHARS {
            return false;
        }
        if c.is_ascii_digit() {
            has_digit = true;
        } else if is_operator(c) {
            has_operator = true;
        } else if !(c.is_whitespace() || matches!(c, '(' | ')' | '.' | ',')) {
            return false;
        }
    }
    has_digit && has_operator
}

pub fn format_number(n: f64) -> String {
    if !n.is_finite() {
        return n.to_string();
    }
    let fixed = format!("{n:.10}");
    let trimmed = fixed.trim_end_matches('0').trim_end_matches('.');
    // Rounding can leave "-0" for a tiny negative value.
    if trimmed == "-0" {
        "0".into()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(expr: &str) -> f64 {
        eval(expr).unwrap_or_else(|error| panic!("{expr:?} failed: {error}"))
    }

    #[test]
    fn eval_follows_operator_precedence() {
        assert_eq!(value("1 + 2 * 3"), 7.0);
        assert_eq!(value("(1+2)*3"), 9.0);
        assert_eq!(value("10 % 4"), 2.0);
        assert_eq!(value("7 - 2 - 1"), 4.0);
        assert_eq!(value("8 / 4 / 2"), 1.0);
    }

    #[test]
    fn eval_power_is_right_associative_and_binds_tighter_than_minus() {
        assert_eq!(value("2^3^2"), 512.0);
        assert_eq!(value("-2^2"), -4.0);
        assert_eq!(value("2^-1"), 0.5);
    }

    #[test]
    fn eval_accepts_signs_decimals_and_thousands_separators() {
        assert_eq!(value("--5"), 5.0);
        assert_eq!(value("+5"), 5.0);
        assert_eq!(value(".5*2"), 1.0);
        assert_eq!(value("1,000 + 2.5"), 1002.5);
        assert_eq!(value("1,234,567"), 1_234_567.0);
    }

    #[test]
    fn eval_accepts_written_multiply_and_divide_signs() {
        assert_eq!(value("3 x 4"), 12.0);
        assert_eq!(value("3×4"), 12.0);
        assert_eq!(value("8÷2"), 4.0);
    }

    #[test]
    fn eval_rejects_division_by_zero_and_overflow() {
        assert!(eval("1/0").is_err());
        assert!(eval("5 % 0").is_err());
        assert!(eval("10^400").is_err());
        assert!(eval("(0-8)^0.5").is_err());
    }

    #[test]
    fn eval_rejects_empty_and_malformed_input() {
        for bad in ["", "   ", "2+", "(1", "1)", "1,,2", ",1", "1,", "1 2", "1e5", "1.2.3", ".", "()", "héllo", "{}%", "שלום", "2 + two", "\u{0}"] {
            assert!(eval(bad).is_err(), "{bad:?} must be an error");
        }
    }

    #[test]
    fn eval_error_messages_are_short_and_plain() {
        for bad in ["", "1/0", "10^400", "2+", "é"] {
            let message = eval(bad).unwrap_err();
            assert!(!message.is_empty() && message.chars().count() <= 60, "{message:?}");
        }
    }

    #[test]
    fn eval_limits_length_and_nesting() {
        assert!(eval(&"9".repeat(201)).is_err());
        assert!(eval(&"é".repeat(100_000)).is_err());
        assert_eq!(value(&format!("{}1{}", "(".repeat(50), ")".repeat(50))), 1.0);
        assert!(eval(&format!("{}1{}", "(".repeat(51), ")".repeat(51))).is_err());
        assert!(eval(&format!("{}1", "-".repeat(60))).is_err());
        assert!(eval(&format!("1{}", "^1".repeat(60))).is_err());
    }

    #[test]
    fn looks_like_math_needs_a_digit_and_an_operator() {
        assert!(looks_like_math("2+2"));
        assert!(looks_like_math("3 x 4"));
        assert!(looks_like_math("(1,000 ÷ 4) × 2.5"));
        assert!(!looks_like_math("12"));
        assert!(!looks_like_math("+"));
        assert!(!looks_like_math("x"));
    }

    #[test]
    fn looks_like_math_rejects_other_characters() {
        assert!(!looks_like_math(""));
        assert!(!looks_like_math("2 + two"));
        assert!(!looks_like_math("héllo 1+1"));
        assert!(!looks_like_math("שלום 1+1"));
        assert!(!looks_like_math("{1+1}"));
        assert!(!looks_like_math(&"1+".repeat(100_000)));
    }

    #[test]
    fn format_number_writes_integers_without_a_point() {
        assert_eq!(format_number(7.0), "7");
        assert_eq!(format_number(-3.0), "-3");
        assert_eq!(format_number(-0.0), "0");
        assert_eq!(format_number(1e20), "100000000000000000000");
    }

    #[test]
    fn format_number_trims_decimals() {
        assert_eq!(format_number(2.5), "2.5");
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(format_number(1.0 / 3.0), "0.3333333333");
        assert_eq!(format_number(-1e-12), "0");
    }

    #[test]
    fn format_number_of_values_that_are_not_finite() {
        assert_eq!(format_number(f64::NAN), "NaN");
        assert_eq!(format_number(f64::INFINITY), "inf");
        assert_eq!(format_number(f64::NEG_INFINITY), "-inf");
    }
}
