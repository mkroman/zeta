use alloc::fmt;
use alloc::string::{String, ToString};
use serde_derive::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NumericLiteral {
    pub digits: String,
    pub radix: u32,
    pub exponent: i32,
    pub base: u8,
}

impl NumericLiteral {
    pub fn one() -> Self {
        NumericLiteral::from(1)
    }

    pub fn from_str(input: &str) -> Option<NumericLiteral> {
        let mut digits = String::new();
        let mut iter = input.chars().peekable();
        while let Some(&x @ '0'..='9') = iter.peek() {
            iter.next();
            digits.push(x);
        }
        let mut radix = 0;
        if let Some('.') = iter.peek() {
            iter.next();
            while let Some(&x @ '0'..='9') = iter.peek() {
                iter.next();
                digits.push(x);
                radix += 1;
            }
        }
        let mut exponent = 0;
        if let Some('e') = iter.peek() {
            iter.next();
            let mut exp = String::new();
            if let Some(&s @ '-') = iter.peek() {
                iter.next();
                exp.push(s);
            }
            while let Some(&x @ '0'..='9') = iter.peek() {
                iter.next();
                exp.push(x);
            }
            exponent = i32::from_str_radix(&exp, 10).ok()?;
        }

        if iter.peek() != None {
            return None;
        }

        Some(NumericLiteral {
            digits,
            radix,
            exponent,
            base: 10,
        })
    }

    pub fn is_integer(&self) -> bool {
        self.radix == 0 && self.exponent >= 0
    }

    pub fn is_integer_n_digits(&self, n_digits: usize) -> bool {
        self.is_integer() && self.digits.len() == n_digits
    }

    pub fn as_integer(&self) -> Option<u64> {
        let value = u64::from_str_radix(&self.digits, self.base as u32).ok()?;
        let exponent = self.exponent - (self.radix as i32);
        let base = self.base as u64;
        if exponent < 0 {
            return None;
        }
        let mult = base.checked_pow(exponent as u32)?;
        value.checked_mul(mult)
    }
}

impl fmt::Display for NumericLiteral {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.base {
            10 => {}
            16 => write!(f, "0x")?,
            8 => write!(f, "0o")?,
            2 => write!(f, "0b")?,
            _ => write!(f, "{}r", self.base)?,
        }
        write!(
            f,
            "{}",
            &self.digits[..self.digits.len() - self.radix as usize]
        )?;
        if self.radix > 0 {
            write!(f, ".")?;
            write!(
                f,
                "{}",
                &self.digits[self.digits.len() - self.radix as usize..]
            )?;
        }
        if self.exponent != 0 {
            let mark = if self.base > 25 {
                '&'
            } else if self.base > 14 {
                'p'
            } else {
                'e'
            };
            write!(f, "{mark}{}", self.exponent)?;
        }
        Ok(())
    }
}

impl From<i64> for NumericLiteral {
    fn from(value: i64) -> Self {
        NumericLiteral {
            digits: value.to_string(),
            radix: 0,
            exponent: 0,
            base: 10,
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::ToString;

    use crate::parsing::numeric_literal::NumericLiteral;

    #[test]
    fn test_as_integer_roundtrips() {
        let examples = [
            "1", "2", "10", "100", "1.0", "1.5", "123.456", "1e5", "1e-5", "23e4", "23e-4",
            "0.001", "0.0042", "0.01e2",
        ];
        for example in examples {
            let Some(lit) = NumericLiteral::from_str(example) else {
                panic!("Failed to parse {:?}", example);
            };
            assert_eq!(example, lit.to_string());
        }
    }

    #[test]
    fn test_as_integer_cases() {
        let positives = ["1", "1e4", "100"];
        let negatives = ["1.0", "1e-1", "1e30", "100000000000000000000"];

        for example in positives {
            let Some(lit) = NumericLiteral::from_str(example) else {
                panic!("Failed to parse {:?}", example);
            };
            assert!(lit.as_integer().is_some());
        }

        for example in negatives {
            let Some(lit) = NumericLiteral::from_str(example) else {
                panic!("Failed to parse {:?}", example);
            };
            assert!(lit.as_integer().is_none());
        }
    }
}
