//! HTML's rules for parsing dimension values, for `width`, `height`, `hspace` and `vspace`
//! (https://html.spec.whatwg.org/multipage/#rules-for-parsing-dimension-values).

/// The value of a dimension attribute. `Integer` is in pixels too: a number written without a point, which
/// is all that some attributes take (Gecko's three: eInteger, eDoubleValue and ePercent).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HtmlDimension {
    Integer(f64),
    Pixels(f64),
    Percent(f64),
}

impl HtmlDimension {
    /// Whether it is 0 or 0%, which some attributes ignore (Gecko: ParseNonzeroHTMLDimension).
    pub fn is_zero(self) -> bool {
        matches!(self, HtmlDimension::Integer(v) | HtmlDimension::Pixels(v) | HtmlDimension::Percent(v) if v == 0.0)
    }
}

/// Parses a dimension attribute (Gecko: nsAttrValue::ParseHTMLDimension); None when it is no dimension.
///
/// White space, digits, a fraction and a percent sign directly after them; whatever follows is ignored,
/// a unit too. A sign or a leading point is no dimension, and neither is an integer part over i32.
pub fn parse_html_dimension(value: &str) -> Option<HtmlDimension> {
    let v = value.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let whole = digits(v);
    v[..whole].parse::<i32>().ok()?;
    let mut end = whole;
    if v[end..].starts_with('.') {
        end += 1 + digits(&v[end + 1..]);
    }
    let number: f64 = v[..end].parse().ok()?;
    Some(if v[end..].starts_with('%') {
        HtmlDimension::Percent(number)
    } else if end == whole {
        HtmlDimension::Integer(number)
    } else {
        HtmlDimension::Pixels(number)
    })
}

/// Parses an attribute that is an integer, brought into `min..=max` (Gecko: nsAttrValue::ParseIntWithBounds);
/// None when it is no integer.
///
/// White space, a sign and digits; whatever follows is ignored. A number over i32 is no integer.
pub fn parse_html_integer(value: &str, min: i32, max: i32) -> Option<i32> {
    let v = value.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let signed = v.strip_prefix(['-', '+']).unwrap_or(v);
    let digits = signed.bytes().take_while(u8::is_ascii_digit).count();
    let end = v.len() - signed.len() + digits;
    v[..end].parse::<i32>().ok().map(|n| n.clamp(min, max))
}

/// Parses the `size` of a `<font>` into HTML's font sizes, 1 to 7 (Gecko: nsContentUtils::ParseLegacyFontSize);
/// None when it is no size.
///
/// White space, a sign and digits; whatever follows is ignored. With a sign it is relative to 3, the normal size.
pub fn parse_legacy_font_size(value: &str) -> Option<u8> {
    let v = value.trim_start_matches([' ', '\t', '\n', '\x0c', '\r']);
    let digits = v.strip_prefix(['-', '+']).unwrap_or(v);
    if !digits.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    // (more than 7 makes no difference, and a long number must not overflow)
    let n = digits.bytes().take_while(u8::is_ascii_digit).fold(0, |n, d| (10 * n + i32::from(d - b'0')).min(7));
    let size = match v.as_bytes()[0] {
        b'-' => 3 - n,
        b'+' => 3 + n,
        _ => n,
    };
    Some(size.clamp(1, 7) as u8)
}

#[cfg(test)]
mod tests {
    use super::{parse_html_dimension as parse, parse_html_integer, parse_legacy_font_size, HtmlDimension::*};

    #[test]
    fn legacy_font_sizes() {
        for (value, want) in [
            ("1", 1), ("7", 7), ("0", 1), ("8", 7), (" \n5", 5), ("5.9", 5), ("4em", 4), ("007", 7), ("+0", 3), ("-0", 3), ("+1", 4), ("-1", 2),
            ("+4", 7), ("+9", 7), ("-2", 1), ("-9", 1), ("99999999999999999999", 7), ("-99999999999999999999", 1),
        ] {
            assert_eq!(parse_legacy_font_size(value), Some(want), "{value:?}");
        }
        for value in ["", " ", "x", "+", "-", "+-1", "+ 1", ".5", "large", "\u{a0}5", "\u{665}"] {
            assert_eq!(parse_legacy_font_size(value), None, "{value:?}");
        }
    }

    #[test]
    fn html_integers() {
        for (value, want) in [("5", 5), (" \n007x", 7), ("+5", 5), ("5.9", 5), ("0", 1), ("-3", 1), ("2000", 1000), ("2147483647", 1000)] {
            assert_eq!(parse_html_integer(value, 1, 1000), Some(want), "{value:?}");
        }
        for value in ["", " ", "x", "-", "+-5", "- 5", ".5", "2147483648", "-2147483649", "\u{a0}5"] {
            assert_eq!(parse_html_integer(value, 1, 1000), None, "{value:?}");
        }
    }

    #[test]
    fn html_dimensions() {
        for (value, want) in [
            ("200", Integer(200.0)), ("   00523   ", Integer(523.0)), ("200.25", Pixels(200.25)), ("200.", Pixels(200.0)), ("200.25in", Pixels(200.25)),
            ("200 %", Integer(200.0)), ("200%abc", Percent(200.0)), ("200.%", Percent(200.0)), ("20.25e2", Pixels(20.25)), ("1.2.3", Pixels(1.2)),
            ("0", Integer(0.0)), ("0.0", Pixels(0.0)), ("0%", Percent(0.0)), ("2147483647", Integer(2147483647.0)), ("5é", Integer(5.0)),
        ] {
            assert_eq!(parse(value), Some(want), "{value:?}");
        }
        for value in ["", " ", "-0", "-200", "+200", "+-200", ".", ".5", ".5%", "abc", "2147483648", "\u{a0}5"] {
            assert_eq!(parse(value), None, "{value:?}");
        }
        assert!(Integer(0.0).is_zero() && Pixels(0.0).is_zero() && Percent(0.0).is_zero() && !Pixels(0.5).is_zero());
    }
}
