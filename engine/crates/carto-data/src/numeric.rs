/// Exact decimal identity of a validated numeric lexeme: sign, significant
/// digits (borrowing the original mantissa), and a power of ten. This does no
/// floating conversion or coefficient allocation. Dot/zero/exponent formatting
/// differences do not change identity; signed zero keeps its sign.
struct DecimalIdentity<'a> {
    negative: bool,
    significant: &'a str,
    exponent: i64,
}

impl<'a> DecimalIdentity<'a> {
    fn of(text: &'a str) -> Option<Self> {
        let negative = text.starts_with('-');
        let unsigned = text.strip_prefix('-').unwrap_or(text);
        let (mantissa, explicit_exponent) = unsigned
            .split_once(['e', 'E'])
            .map_or((unsigned, None), |(mantissa, exponent)| {
                (mantissa, Some(exponent))
            });
        let first = mantissa
            .bytes()
            .position(|byte| matches!(byte, b'1'..=b'9'));
        let Some(first) = first else {
            return Some(Self {
                negative,
                significant: "",
                exponent: 0,
            });
        };
        let last = mantissa
            .bytes()
            .rposition(|byte| matches!(byte, b'1'..=b'9'))?;
        let fractional = mantissa
            .split_once('.')
            .map_or(0, |(_, digits)| digits.len());
        let trailing = mantissa[last + 1..]
            .bytes()
            .filter(u8::is_ascii_digit)
            .count();
        let exponent = explicit_exponent
            .map_or(Some(0), |value| value.parse::<i64>().ok())?
            .checked_sub(i64::try_from(fractional).ok()?)?
            .checked_add(i64::try_from(trailing).ok()?)?;
        Some(Self {
            negative,
            significant: &mantissa[first..=last],
            exponent,
        })
    }

    fn same_value(&self, other: &DecimalIdentity<'_>) -> bool {
        self.negative == other.negative
            && self.exponent == other.exponent
            && self
                .significant
                .bytes()
                .filter(|byte| *byte != b'.')
                .eq(other.significant.bytes().filter(|byte| *byte != b'.'))
    }
}

pub(crate) fn same_decimal_value(a: &str, b: &str) -> bool {
    DecimalIdentity::of(a)
        .zip(DecimalIdentity::of(b))
        .is_some_and(|(left, right)| left.same_value(&right))
}
