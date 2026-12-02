//! Decimal numbers of the schema (MIKSPEC-0107.R3).

/// The value of `text`, which is a plain decimal number with an optional
/// sign, fraction and exponent, and not `inf`, `nan` or another notation.
pub fn decimal(text: &str) -> Option<f64> {
    let rest = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (mantissa, exponent) = match rest.split_once(['e', 'E']) {
        Some((m, e)) => (m, Some(e)),
        None => (rest, None),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (mantissa, None),
    };

    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || fraction.is_some_and(|f| !digits(f)) {
        return None;
    }
    if exponent.is_some_and(|e| !digits(e.strip_prefix(['-', '+']).unwrap_or(e))) {
        return None;
    }

    let value: f64 = text.parse().ok()?;
    value.is_finite().then_some(value)
}

#[cfg(test)]
mod tests {
    use super::decimal;

    #[test]
    fn reads_plain_decimal_numbers() {
        assert_eq!(decimal("1"), Some(1.0));
        assert_eq!(decimal("-0.5"), Some(-0.5));
        assert_eq!(decimal("+2.25"), Some(2.25));
        assert_eq!(decimal("1e3"), Some(1000.0));
        assert_eq!(decimal("1.5E-2"), Some(0.015));
    }

    #[test]
    fn refuses_other_notations() {
        for text in [
            "", ".5", "5.", "1.2.3", "inf", "nan", "0x10", "1e", "1e+", "--1", "1_0", " 1", "1e999",
        ] {
            assert_eq!(decimal(text), None, "{text:?}");
        }
    }
}
