// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use super::BigInt;
use crate::output::Digits;
use alloc::borrow::ToOwned;
use alloc::format;
use alloc::string::{String, ToString};
use core::cmp::Ord;
use core::fmt;
use core::ops::{Add, Div, Mul, Neg, Rem, Sub};
use num_rational::BigRational as NumRat;
use num_traits::sign::Signed;
use num_traits::{One, ToPrimitive, Zero};
use serde_derive::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Hash)]
pub struct BigRat {
    inner: NumRat,
}

impl BigRat {
    pub fn one() -> BigRat {
        BigRat {
            inner: NumRat::one(),
        }
    }

    pub fn zero() -> BigRat {
        BigRat {
            inner: NumRat::zero(),
        }
    }

    pub fn ratio(numerator: &BigInt, denominator: &BigInt) -> BigRat {
        BigRat {
            inner: NumRat::new(numerator.inner().clone(), denominator.inner().clone()),
        }
    }

    pub fn small_ratio(numerator: i64, denominator: i64) -> BigRat {
        BigRat {
            inner: NumRat::new(
                BigInt::from(numerator).into_inner(),
                BigInt::from(denominator).into_inner(),
            ),
        }
    }

    pub fn into_inner(self) -> NumRat {
        self.inner
    }

    pub fn numer(&self) -> BigInt {
        BigInt::from(self.inner.numer().clone())
    }

    pub fn denom(&self) -> BigInt {
        BigInt::from(self.inner.denom().clone())
    }

    pub fn abs(&self) -> BigRat {
        BigRat {
            inner: self.inner.abs(),
        }
    }

    pub fn as_float(&self) -> f64 {
        self.inner.to_f64().unwrap()
    }

    pub fn pow(&self, exp: i32) -> BigRat {
        BigRat {
            inner: self.inner.pow(exp),
        }
    }

    // Checks if this is a small-period recurring number. Returns the
    // digits that recur as well as the period.
    //
    // Indicate recurring decimal sequences up to 10 digits long. The
    // rule here checks if the current remainder (`cursor`) divides
    // cleanly into b^N-1 where b is the base and N is the number of
    // digits to check, then the result of that division is the digits
    // that recur. So for example in 1/7, after the decimal point the
    // remainder will be 1/7, and 7 divides cleanly into 999999 to
    // produce 142857, the digits which recur. For remainders with a
    // numerator other than 1, the numerator is ignored during this
    // check, and then multiply the digits by it afterwards.
    //
    // This is done in machine ints because the extra range isn't
    // necessary.
    fn is_recurring(&self, base: u8, max_period: u32) -> Option<(i64, u32)> {
        assert!(max_period < 18);
        let numer = self.numer().as_int()?;
        let denom = self.denom().as_int()?;
        for i in 1..max_period {
            let test = (base as i64).pow(i) - 1;
            if test % denom == 0 {
                // Recurring digits
                let digits = (test / denom) * numer;
                return Some((digits, i));
            }
        }
        None
    }

    // Every decimal sequence for a rational number will eventually repeat,
    // even if the repeating part is [0].
    // Calculate how many digits come before it repeats.
    // Can fail if the prefix is longer than `limit` digits.
    fn num_non_repeating_digits(&self, base: u8, limit: u32) -> Option<u32> {
        let mut qp = self.denom().clone();
        let one = BigInt::one();
        let ten = BigInt::from(base as u64);
        // Can find longer prefixes than limit if the GCD is ever larger than the base.
        for i in 0u32..=limit {
            let g = BigInt::gcd(&qp, &ten);
            if g == one {
                return Some(i);
            }
            qp = &qp / &g;
        }
        None
    }

    fn to_digits_impl(&self, base: u8, digits: Digits) -> (bool, String) {
        let sign = *self < BigRat::zero();
        let rational = self.abs();
        let num = rational.numer();
        let den = rational.denom();
        let intdigits = (&num / &den).size_in_base(base) as u32;
        let mut buf = String::new();
        if sign {
            buf.push('-');
        }
        match base {
            10 => {}
            2 => buf.push_str("0b"),
            8 => buf.push_str("0o"),
            16 => buf.push_str("0x"),
            _ => buf.push_str(&format!("{base}r")),
        }
        let zero = BigRat::zero();
        let one = BigInt::one();
        let ten = BigInt::from(base as u64);
        let ten_rational = BigRat::ratio(&ten, &one);
        let mut cursor = &rational / &BigRat::ratio(&ten.pow(intdigits), &one);
        let mut n = 0;
        let mut only_zeros = true;
        let mut zeros = 0;
        let mut placed_decimal = false;
        let mut period_start_remainder = None;
        let mut skip_bail_check = false;
        let check_at_least = match digits {
            Digits::Default | Digits::Scientific | Digits::Engineering => 6,
            Digits::FullInt | Digits::Fraction => 1000,
            Digits::Digits(n) => n as u32,
        };
        let num_non_repeating = self.num_non_repeating_digits(base, check_at_least);

        loop {
            let exact = cursor == zero;
            let placed_ints = n >= intdigits;
            let ndigits = match digits {
                Digits::Default | Digits::Scientific | Digits::Engineering => 6,
                Digits::FullInt | Digits::Fraction => 1000,
                Digits::Digits(n) => intdigits as i32 + n as i32,
            };
            // Conditions for exiting:
            // 1. The number is already exact and all the integer
            //    positions have been placed, or
            // 2. The number is not exact, but all the integer positions
            //    have been placed, and no more digits should be added
            //    as the number is getting too long.
            let after_radix = n as i32 - zeros as i32;
            let max_radix = core::cmp::max(intdigits as i32, ndigits);

            if !skip_bail_check {
                let bail = (exact && placed_ints) || after_radix > max_radix;

                // Before bailing, first check if adding a few
                // extra digits would yield a recurring decimal.
                if bail && !exact && num_non_repeating.is_some() {
                    if cursor.is_recurring(base, 8).is_some() {
                        skip_bail_check = true;
                    }
                }

                if bail && !skip_bail_check {
                    return (exact, buf);
                }
            }

            if n == intdigits {
                buf.push('.');
                placed_decimal = true;
            }

            // Handle recurring decimals
            if placed_decimal {
                if let Some(num_non_repeating) = num_non_repeating {
                    if Some(&cursor) == period_start_remainder.as_ref() {
                        // If the remainder is the same as it was after the end
                        // of the non-repeating digits, then this is where it repeats.
                        let period = n - num_non_repeating - intdigits;
                        buf.insert(buf.len() - period as usize, '[');
                        if period > 10 {
                            buf.push_str(", period ");
                            buf.push_str(&period.to_string());
                        }
                        buf.push_str("]...");
                        return (true, buf);
                    } else if n == intdigits + num_non_repeating {
                        period_start_remainder = Some(cursor.clone());
                    }
                }
            }

            let digit = &(&(&cursor.numer() * &ten) / &cursor.denom()) % &ten;
            let v: Option<i64> = digit.as_int();
            let v = v.unwrap();
            if v != 0 {
                only_zeros = false
            } else if only_zeros {
                zeros += 1;
            }
            if v != 0 || !only_zeros || n >= intdigits - 1 {
                buf.push(core::char::from_digit(v as u32, base as u32).unwrap());
            }
            cursor = &cursor * &ten_rational;
            cursor = &cursor - &BigRat::ratio(&digit, &one);
            n += 1;
        }
    }

    pub fn to_scientific(&self, base: u8, digits: Digits) -> (bool, String) {
        let num = self.numer();
        let den = self.denom();
        let absnum = num.abs();
        let intdigits = if &absnum > &den {
            (&absnum / &den).next_power_of(base) as i64 - 1
        } else {
            -((&den / &absnum).next_power_of(base) as i64)
        };
        let absexp = BigInt::from(base as i64).pow((intdigits as i64).abs() as u32);

        let rational = if intdigits > 0 {
            self * &BigRat::ratio(&BigInt::one(), &absexp)
        } else {
            self * &BigRat::ratio(&absexp, &BigInt::one())
        };
        let ten = BigRat::small_ratio(base as i64, 1);
        let (mut rational, mut intdigits) = if rational.abs() == ten {
            (&rational / &ten, intdigits + 1)
        } else {
            (rational, intdigits)
        };

        if digits == Digits::Engineering {
            let adjust = (intdigits % 3 + 3) % 3;
            rational = &rational
                * &BigRat::ratio(
                    &BigInt::from(base as i64).pow(adjust as u32),
                    &BigInt::one(),
                );
            intdigits -= adjust;
        }

        let (is_exact, mut result) = rational.to_digits_impl(base, digits);
        if !result.contains('.') {
            result.push('.');
            result.push('0');
        }
        if base > 25 {
            result.push('&');
        } else if base > 14 {
            result.push('p');
        } else {
            result.push('e');
        }
        result.push_str(&format!("{}", intdigits));
        (is_exact, result)
    }

    pub fn to_string(&self, base: u8, digits: Digits) -> (bool, String) {
        if self == &BigRat::small_ratio(0, 1) {
            return (true, "0".to_owned());
        }

        if digits == Digits::Fraction {
            return (true, format!("{}", self));
        }

        let abs = self.abs();
        let is_computer_base = base == 2 || base == 8 || base == 16 || base == 32;
        let is_computer_integer = is_computer_base && self.denom() == BigInt::one();
        let can_use_sci =
            (digits == Digits::Default || digits == Digits::Engineering) && !is_computer_integer;
        let in_range_for_sci = &abs >= &BigRat::small_ratio(1_000_000_000, 1)
            || &abs <= &BigRat::small_ratio(1, 1_000_000_000);

        if digits == Digits::Scientific || can_use_sci && in_range_for_sci {
            self.to_scientific(base, digits)
        } else {
            self.to_digits_impl(base, digits)
        }
    }
}

impl From<NumRat> for BigRat {
    fn from(inner: NumRat) -> BigRat {
        BigRat { inner }
    }
}

impl From<BigInt> for BigRat {
    fn from(value: BigInt) -> Self {
        BigRat {
            inner: NumRat::from(value.into_inner()),
        }
    }
}

impl From<i64> for BigRat {
    fn from(value: i64) -> Self {
        BigRat {
            inner: NumRat::from(num_bigint::BigInt::from(value)),
        }
    }
}

impl From<f64> for BigRat {
    fn from(value: f64) -> BigRat {
        let inner = NumRat::from_float(value).unwrap();
        BigRat { inner }
    }
}

impl fmt::Display for BigRat {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        self.inner.fmt(fmt)
    }
}

impl<'a> Add for &'a BigRat {
    type Output = BigRat;

    fn add(self, rhs: &'a BigRat) -> BigRat {
        BigRat {
            inner: &self.inner + &rhs.inner,
        }
    }
}

impl<'a> Sub for &'a BigRat {
    type Output = BigRat;

    fn sub(self, rhs: &'a BigRat) -> BigRat {
        BigRat {
            inner: &self.inner - &rhs.inner,
        }
    }
}

impl<'a> Neg for &'a BigRat {
    type Output = BigRat;

    fn neg(self) -> BigRat {
        BigRat {
            inner: -&self.inner,
        }
    }
}

impl<'a> Mul for &'a BigRat {
    type Output = BigRat;

    fn mul(self, rhs: &'a BigRat) -> BigRat {
        BigRat {
            inner: &self.inner * &rhs.inner,
        }
    }
}

impl<'a> Div for &'a BigRat {
    type Output = BigRat;

    fn div(self, rhs: &'a BigRat) -> BigRat {
        BigRat {
            inner: &self.inner / &rhs.inner,
        }
    }
}

impl<'a> Rem for &'a BigRat {
    type Output = BigRat;

    fn rem(self, rhs: &'a BigRat) -> BigRat {
        BigRat {
            inner: &self.inner % &rhs.inner,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::output::Digits;
    use crate::types::{BigInt, BigRat};
    use alloc::borrow::ToOwned;

    #[test]
    fn test_scientific_small() {
        let googol = BigRat::ratio(&BigInt::pow(&BigInt::from(10), 100), &BigInt::one());
        assert_eq!(
            googol.to_scientific(10, Digits::Default),
            (true, "1.0e100".to_owned())
        );
        assert_eq!(
            (&BigRat::one() / &googol).to_scientific(10, Digits::Default),
            (true, "1.0e-100".to_owned())
        );
        assert_eq!(
            (-&googol).to_scientific(10, Digits::Default),
            (true, "-1.0e100".to_owned())
        );
        assert_eq!(
            (&-&BigRat::one() / &googol).to_scientific(10, Digits::Default),
            (true, "-1.0e-100".to_owned())
        );
        let googol_plus = &googol + &BigRat::one();
        assert_eq!(
            googol_plus.to_scientific(10, Digits::Default),
            (false, "1.000000e100".to_owned())
        );
        assert_eq!(
            (&BigRat::one() / &googol_plus).to_scientific(10, Digits::Default),
            (false, "9.999999e-101".to_owned())
        );
        assert_eq!(
            (-&googol_plus).to_scientific(10, Digits::Default),
            (false, "-1.000000e100".to_owned())
        );
        assert_eq!(
            (&-&BigRat::one() / &googol_plus).to_scientific(10, Digits::Default),
            (false, "-9.999999e-101".to_owned())
        );
        let googol_minus = &googol - &BigRat::one();
        assert_eq!(
            googol_minus.to_scientific(10, Digits::Default),
            (false, "9.999999e99".to_owned())
        );
        assert_eq!(
            (&BigRat::one() / &googol_minus).to_scientific(10, Digits::Default),
            (false, "1.000000e-100".to_owned())
        );
        assert_eq!(
            (-&googol_minus).to_scientific(10, Digits::Default),
            (false, "-9.999999e99".to_owned())
        );
        assert_eq!(
            (&-&BigRat::one() / &googol_minus).to_scientific(10, Digits::Default),
            (false, "-1.000000e-100".to_owned())
        );
    }

    #[test]
    fn test_non_repeating() {
        let cases = [
            // (base, num, den, expected digits)
            (10, 1, 3, 0),     // 0.[3]
            (10, 1, 7, 0),     // 0.[142857]
            (10, 1, -3, 0),    // -0.[3]
            (10, 1000, 3, 0),  // 333.[3]
            (10, -1000, 3, 0), // -333.[3]
            (10, 1, 30, 1),    // 0.0[3]
            (10, 1, 8, 3),     // 0.125[0]
            (10, 1, 700, 2),   // 0.00[142857]
            (10, 1, 3937, 0),  // 0.[period 210]
            (2, -1000, 3, 0),  // -101001101.[01]
        ];
        for (base, num, den, expected) in cases {
            let ratio = BigRat::small_ratio(num, den);
            assert_eq!(ratio.num_non_repeating_digits(base, 100), Some(expected));
        }
    }

    #[test]
    fn test_long_prefix_short_period() {
        // num_non_repeating_digits() will return a large value for this
        let den = &BigInt::pow(&BigInt::from(2), 90) * &BigInt::from(7);
        let val = BigRat::ratio(&BigInt::one(), &den);
        let (exact, s) = val.to_string(10, Digits::FullInt);
        assert!(exact);
        assert_eq!(s, "0.000000000000000000000000000115399080992330869820230007264224728455051912793091365269252232[142857]...");
    }
}
