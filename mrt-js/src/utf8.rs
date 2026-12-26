//! UTF-8 to a JS string's characters, for `TextDecoder`: encoding_rs, as in Firefox.
//! `Global_mrtDecodeUTF8` in mrt_js.cpp calls these and owns the buffers.
//! No function here takes a null pointer, so the caller handles empty input.

use encoding_rs::{DecoderResult, UTF_8, mem};
use std::slice::{from_raw_parts, from_raw_parts_mut};

/// How many bytes at the end of `bytes` are the start of a character whose other bytes could follow.
fn unfinished(bytes: &[u8]) -> usize {
    for n in 1..=bytes.len().min(3) {
        let end = &bytes[bytes.len() - n..];
        if end[0] & 0xc0 != 0x80 {
            let open = std::str::from_utf8(end).is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none());
            return if open { n } else { 0 };
        }
    }
    0
}

/// `bytes` as UTF-16 in `out`, which has room for one unit more than there are bytes, and the length.
/// Each malformed sequence is U+FFFD, or with `fatal` the answer is `None`. A BOM is kept.
fn to_utf16(bytes: &[u8], out: &mut [u16], fatal: bool) -> Option<usize> {
    let mut decoder = UTF_8.new_decoder_without_bom_handling();
    if fatal {
        let (result, _, written) = decoder.decode_to_utf16_without_replacement(bytes, out, true);
        return (result == DecoderResult::InputEmpty).then_some(written);
    }
    Some(decoder.decode_to_utf16(bytes, out, true).2)
}

/// [`unfinished`] for `__mrtDecodeUTF8`.
#[unsafe(no_mangle)]
extern "C" fn mrt_utf8_unfinished(bytes: *const u8, len: usize) -> usize {
    unfinished(unsafe { from_raw_parts(bytes, len) })
}

/// Whether the text is well-formed and has no character above U+00FF.
#[unsafe(no_mangle)]
extern "C" fn mrt_utf8_is_latin1(bytes: *const u8, len: usize) -> bool {
    mem::is_utf8_latin1(unsafe { from_raw_parts(bytes, len) })
}

/// Text that `mrt_utf8_is_latin1` accepted, one byte a character, in `out` (`len` bytes); its length.
#[unsafe(no_mangle)]
extern "C" fn mrt_utf8_to_latin1(bytes: *const u8, len: usize, out: *mut u8) -> usize {
    mem::convert_utf8_to_latin1_lossy(unsafe { from_raw_parts(bytes, len) }, unsafe { from_raw_parts_mut(out, len) })
}

/// [`to_utf16`] for `__mrtDecodeUTF8`: `out` has `len + 1` units; `usize::MAX` for `None`.
#[unsafe(no_mangle)]
extern "C" fn mrt_utf8_to_utf16(bytes: *const u8, len: usize, out: *mut u16, fatal: bool) -> usize {
    to_utf16(unsafe { from_raw_parts(bytes, len) }, unsafe { from_raw_parts_mut(out, len + 1) }, fatal).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfinished_characters() {
        let cases: &[(&[u8], usize)] = &[
            (b"", 0), (b"a", 0), (b"a\xc3", 1), (b"\xc3\xa9", 0), (b"\xe2\x82", 2), (b"\xe2\x82\xac", 0), (b"\xf0\x9f\x98", 3),
            (b"\xf0\x9f\x98\x80", 0), (b"\x80\x80\x80\x80", 0), (b"\xc0", 0), (b"\xff", 0), (b"\xe0\x80", 0), (b"\xed\xa0", 0),
            (b"\xf4\x90", 0), (b"\xf4\x8f", 2), (b"\xc3\xa9\x80", 0),
        ];
        for (bytes, n) in cases {
            assert_eq!(unfinished(bytes), *n, "{bytes:x?}");
        }
    }
}
