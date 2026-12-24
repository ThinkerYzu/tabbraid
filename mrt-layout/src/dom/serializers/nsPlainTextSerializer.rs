// Gecko: dom/serializers/nsPlainTextSerializer.cpp
//
// REDUCED to HardWrapString and what it calls. Its one caller, HTMLTextAreaElement::SubmitNamesValues,
// always passes OutputLFLineBreak | OutputPreformatted | OutputPersistNBSP | OutputBodyOnly |
// OutputWrap, so there is no indentation, quoting, trimming or format=flowed here.
use crate::*;

// Gecko: dom/serializers/nsPlainTextSerializer.cpp GetUnicharWidth
// The columns a character takes: -1 for a control character, 0 for a combining mark, 2 for a wide one.
fn GetUnicharWidth(aCh: u32) -> i32 {
    /* test for 8-bit control characters */
    if aCh == 0 {
        return 0;
    }
    if aCh < 32 || (aCh >= 0x7f && aCh < 0xa0) {
        return -1;
    }

    /* The first combining char in Unicode is U+0300 */
    if aCh < 0x0300 {
        return 1;
    }

    let gc = UnicodeProperties::CharType(aCh);
    if gc == GeneralCategory::Nonspacing_Mark || gc == GeneralCategory::Enclosing_Mark {
        return 0;
    }

    /* if we arrive here, ucs is not a combining or C0/C1 control character */

    /* fast test for majority of non-wide scripts */
    if aCh < 0x1100 {
        return 1;
    }

    if UnicodeProperties::IsEastAsianWidthFW(aCh) { 2 } else { 1 }
}

// Gecko: dom/serializers/nsPlainTextSerializer.cpp GetUnicharStringWidth
// It stops once the width is over aLimit: Gecko measures all that is left of a line for each line it
// makes of it, which takes seconds for a long one.
fn GetUnicharStringWidth(aString: &[u16], aLimit: u32) -> u32 {
    let mut width = 0;
    for c in char::decode_utf16(aString.iter().copied()) {
        let w = GetUnicharWidth(c.map_or_else(|e| e.unpaired_surrogate() as u32, |c| c as u32));
        // Taking 1 as the width of non-printable character, for bug 94475.
        width += if w < 0 { 1 } else { w as u32 };
        if width > aLimit {
            break;
        }
    }
    width
}

// Gecko: dom/serializers/nsPlainTextSerializer.cpp CurrentLine::FindWrapIndexForContent
// (aUseLineBreaker is true, the prefix has no width and aContent has no newline)
fn FindWrapIndexForContent(aContent: &[u16], aWrapColumn: u32) -> usize {
    let mut goodSpace = 0;
    // We advance one line break point at a time from the beginning of the
    // mContent until we find a width less than or equal to wrap column.
    let mut width = 0;
    // (LineBreakIteratorUtf16::Next passes over the break at 0)
    for originalNextGoodSpace in GetDefaultLineSegmenter().segment_utf16(aContent).filter(|&p| p != 0) {
        // Trim space at the tail. UAX#14 doesn't have break opportunity for
        // ASCII space at the tail.
        let mut nextGoodSpace = originalNextGoodSpace;
        while nextGoodSpace > 0 && aContent[nextGoodSpace - 1] == b' ' as u16 {
            nextGoodSpace -= 1;
        }
        if nextGoodSpace == 0 {
            // Restore the original nextGoodSpace.
            nextGoodSpace = originalNextGoodSpace;
        }
        width += GetUnicharStringWidth(aContent.get(goodSpace..nextGoodSpace).unwrap_or(&[]), aWrapColumn);
        if width > aWrapColumn {
            // The next break point makes the width exceeding the wrap column, so
            // goodSpace is what we want.
            break;
        }
        goodSpace = nextGoodSpace;
    }
    goodSpace
}

/// `aString` with line breaks where a textarea with wrap=hard shows them: each line of it is broken at
/// line break opportunities so that it takes no more than `aWrapColumn` columns. A word that is longer
/// is not broken, and nothing after one that starts a line is.
// Gecko: dom/serializers/nsPlainTextSerializer.cpp nsPlainTextSerializer::HardWrapString, with
// PerformWrapAndOutputCompleteLines for each line
pub fn HardWrapString(aString: &str, aWrapColumn: u32) -> String {
    let string: Vec<u16> = aString.encode_utf16().collect();
    let mut output: Vec<u16> = Vec::with_capacity(string.len() + string.len() / 16);
    for (i, line) in string.split(|&c| c == b'\n' as u16).enumerate() {
        if i > 0 {
            output.push(b'\n' as u16);
        }
        let mut content = line;
        while GetUnicharStringWidth(content, aWrapColumn) > aWrapColumn {
            let goodSpace = FindWrapIndexForContent(content, aWrapColumn);
            if goodSpace == 0 || goodSpace >= content.len() {
                // Nothing to do.
                break;
            }
            // Found a place to break
            output.extend_from_slice(&content[..goodSpace]);
            output.push(b'\n' as u16);
            // Trim a char at the break position only if the line break was a space (nsCRT::IsAsciiSpace).
            let bySpace = matches!(content[goodSpace], 0x20 | 0x09 | 0x0D);
            content = &content[goodSpace + bySpace as usize..];
        }
        output.extend_from_slice(content);
    }
    String::from_utf16_lossy(&output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_wrap() {
        for (text, cols, wrapped) in [
            ("aaa bbb ccc ddd", 5, "aaa\nbbb\nccc\nddd"),
            ("aaa bbb ccc ddd", 7, "aaa bbb\nccc ddd"),
            ("aaa bbb ccc ddd", 20, "aaa bbb ccc ddd"),
            ("", 5, ""),
            ("\n\naa bb\n", 3, "\n\naa\nbb\n"),
            // one space of several goes
            ("aaa   bbb", 5, "aaa\n  bbb"),
            // nothing breaks before a word that is too long, nor after it
            ("abcdefgh ij kl", 5, "abcdefgh ij kl"),
            ("ab abcdefgh ij", 5, "ab\nabcdefgh ij"),
            // wide characters take two columns, combining marks none
            ("\u{4e00}\u{4e01}\u{4e02}", 4, "\u{4e00}\u{4e01}\n\u{4e02}"),
            ("e\u{301}e\u{301} e\u{301}e\u{301}", 5, "e\u{301}e\u{301} e\u{301}e\u{301}"),
            ("aa\u{a0}bb cc", 5, "aa\u{a0}bb\ncc"),
        ] {
            assert_eq!(HardWrapString(text, cols), wrapped, "{text:?} at {cols}");
        }
    }

    // The work for a line must not grow with the square of its length.
    #[test]
    fn hard_wrap_long_line() {
        let start = std::time::Instant::now();
        let wrapped = HardWrapString(&"word ".repeat(400_000), 20);
        assert_eq!(wrapped.lines().count(), 100_000);
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }
}
