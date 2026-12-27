//! The value of a color attribute: `bgcolor`, `color` on an `<hr>` and a `<font>`, and `text` and `link` on a
//! `<body>`.

use style::color::AbsoluteColor;

/// Parses a color attribute (Gecko: nsAttrValue::ParseColor); None when it is empty or only white space.
///
/// `transparent`, a color name, `#rgb` or `#rrggbb`; anything else goes through HTML's rules for old
/// colors, which make a color of every text ("chucknorris" is a red).
pub(crate) fn parse(value: &str) -> Option<AbsoluteColor> {
    // (CompressWhitespace)
    let space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r');
    let value = value.split(space).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    if value.is_empty() {
        return None;
    }
    if value.eq_ignore_ascii_case("transparent") {
        return Some(AbsoluteColor::srgb_legacy(0, 0, 0, 0.0));
    }
    let known = match value.strip_prefix('#') {
        Some(hex) if matches!(hex.len(), 3 | 6) => cssparser::color::parse_hash_color(hex.as_bytes()).ok().map(|(r, g, b, _)| (r, g, b)),
        Some(_) => None,
        None => cssparser::color::parse_named_color(&value).ok(),
    };
    let (r, g, b) = known.unwrap_or_else(|| loose_hex(&value));
    Some(AbsoluteColor::srgb_legacy(r, g, b, 1.0))
}

/// The color of a text that is no known color: a third of it for each component, in hex, where a
/// character that is no hex digit is a 0 (Gecko: NS_LooseHexToRGB). It counts UTF-16 units.
fn loose_hex(value: &str) -> (u8, u8, u8) {
    let units: Vec<u16> = value.encode_utf16().take(128).collect();
    let mut spec = units.strip_prefix(&[u16::from(b'#')]).unwrap_or(&units);
    let digit = |unit: Option<&u16>| unit.and_then(|&u| char::from_u32(u.into())).and_then(|c| c.to_digit(16)).unwrap_or(0) as u8;
    // The length of a component; the last component can be shorter.
    let stride = spec.len().div_ceil(3);
    // Of a component only the last 8 characters count, and of these not the ones that are zero in all
    // three, down to 2.
    let mut kept = stride;
    if kept > 8 {
        spec = &spec[kept - 8..];
        kept = 8;
    }
    while kept > 2 && (0..3).all(|c| digit(spec.get(c * stride)) == 0) {
        spec = &spec[1..];
        kept -= 1;
    }
    let component = |c: usize| (0..stride.min(2)).fold(0, |n, i| n * 16 + digit(spec.get(c * stride + i)));
    (component(0), component(1), component(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_attributes() {
        for (value, want) in [
            ("red", (255, 0, 0)), (" ReD\n", (255, 0, 0)), ("#0f8", (0, 255, 136)), ("#00FF80", (0, 255, 128)), ("00ff80", (0, 255, 128)),
            ("chucknorris", (192, 0, 0)), ("#", (0, 0, 0)), ("#12", (1, 2, 0)), ("f", (15, 0, 0)), ("#ff00ff80", (255, 15, 128)),
            ("000012000034000056", (0x12, 0x34, 0x56)), ("é", (0, 0, 0)), ("light  blue", (0, 11, 224)),
        ] {
            assert_eq!(parse(value), Some(AbsoluteColor::srgb_legacy(want.0, want.1, want.2, 1.0)), "{value:?}");
        }
        assert_eq!(parse("Transparent"), Some(AbsoluteColor::srgb_legacy(0, 0, 0, 0.0)));
        assert_eq!(parse(""), None);
        assert_eq!(parse(" \t"), None);
    }
}
