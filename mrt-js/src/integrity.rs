//! Subresource Integrity: a response's body against its request's `integrity`, as Gecko checks it
//! (dom/security/SRIMetadata.cpp and SRICheck.cpp).
//!
//! `mrt-api` compiles this file too, for the responses it fetches; the runtime itself loads only
//! blob: URLs.

use sha2::Digest;

/// SRIMetadata::MAX_ALTERNATE_HASHES: the hashes that count, the first ones
const MAX_HASHES: usize = 256;

/// NS_IsAsciiWhitespace, what separates the items: a form feed is not in it
const SPACES: [char; 4] = [' ', '\t', '\r', '\n'];

/// From the weakest to the strongest
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Algorithm {
    Sha256,
    Sha384,
    Sha512,
}

/// Whether a response with these bytes may be given to a page that asked for `integrity`.
///
/// Only the hashes of the strongest algorithm in it count, and one of them must match. An integrity
/// without a hash that Firefox understands allows every response. An opaque response is the caller's
/// to refuse, whatever a non-empty integrity says.
pub fn matches(integrity: &str, body: &[u8]) -> bool {
    let mut strongest = None;
    let mut hashes = Vec::new();
    for (algorithm, hash) in integrity.split(SPACES).filter_map(parse) {
        if strongest < Some(algorithm) {
            strongest = Some(algorithm);
            hashes.clear();
        }
        if strongest == Some(algorithm) && hashes.len() < MAX_HASHES {
            hashes.push(hash);
        }
    }
    let computed = match strongest {
        None => return true,
        Some(Algorithm::Sha256) => sha2::Sha256::digest(body).to_vec(),
        Some(Algorithm::Sha384) => sha2::Sha384::digest(body).to_vec(),
        Some(Algorithm::Sha512) => sha2::Sha512::digest(body).to_vec(),
    };
    hashes.iter().any(|hash| decode(hash, b"+/").or_else(|| decode(hash, b"-_")).is_some_and(|bytes| bytes == computed))
}

/// One item of the list, "sha256-<hash>?<options>": its algorithm and its hash as written. None when
/// it does not count: another algorithm, or a hash that is not base64 (nsCSPParser::isValidBase64Value).
fn parse(item: &str) -> Option<(Algorithm, &str)> {
    let (algorithm, rest) = item.split_once('-')?;
    let algorithm = match algorithm {
        "sha256" => Algorithm::Sha256,
        "sha384" => Algorithm::Sha384,
        "sha512" => Algorithm::Sha512,
        _ => return None,
    };
    let hash = rest.split('?').next()?;
    let digits = hash.strip_suffix('=').unwrap_or(hash);
    let digits = digits.strip_suffix('=').unwrap_or(digits);
    let valid = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/-_".contains(&b));
    valid.then_some((algorithm, hash))
}

/// The bytes of a base64 string whose last two digits are `last`, as Gecko's Base64Decode reads it:
/// padding may be missing, but is refused where it does not complete four characters, and the bits
/// left over at the end are not looked at.
fn decode(text: &str, last: &[u8; 2]) -> Option<Vec<u8>> {
    let mut digits = text.as_bytes();
    if digits.len() % 4 == 0 {
        digits = digits.strip_suffix(b"==").or_else(|| digits.strip_suffix(b"=")).unwrap_or(digits);
    }
    if digits.len() % 4 == 1 {
        return None;
    }
    let mut bytes = Vec::with_capacity(digits.len() * 3 / 4);
    let (mut bits, mut count) = (0u32, 0);
    for &digit in digits {
        let value = match digit {
            b'A'..=b'Z' => digit - b'A',
            b'a'..=b'z' => digit - b'a' + 26,
            b'0'..=b'9' => digit - b'0' + 52,
            _ => 62 + last.iter().position(|&l| l == digit)? as u8,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push((bits >> count) as u8);
        }
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::matches;

    // the hashes of "abc"
    const ABC_256: &str = "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=";
    const ABC_384: &str = "sha384-ywB1P0WjXou1oD1pmsZQBycsMqsO3tFjGotgWkP/W+2AhgcroefMI1i67KE0yCWn";
    const NOT_ABC_256: &str = "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";

    #[test]
    fn the_strongest_algorithm_counts() {
        assert!(matches(ABC_256, b"abc"));
        assert!(!matches(ABC_256, b"abd"));
        assert!(matches(NOT_ABC_256, b""));
        assert!(matches(&format!("{NOT_ABC_256} {ABC_256}"), b"abc"));
        assert!(matches(&format!("{NOT_ABC_256}\n{ABC_384}"), b"abc"));
        assert!(!matches(&format!("{NOT_ABC_256} \x0c{ABC_256}"), b"abc"));
        assert!(!matches(&format!("{ABC_256} sha384-AAAA"), b"abc"));
    }

    #[test]
    fn what_firefox_does_not_understand_is_left_out() {
        for integrity in ["", " ", "sha256", "sha256-", "sha256-==", "sha256-?a", "sha256-a!b", "SHA256-AAAA", "sha1-AAAA", "-AAAA"] {
            assert!(matches(integrity, b"abc"), "{integrity:?}");
            assert!(!matches(&format!("{integrity} {NOT_ABC_256}"), b"abc"), "{integrity:?}");
        }
    }

    #[test]
    fn both_base64_alphabets_with_and_without_padding() {
        let bare = ABC_256.trim_end_matches('=');
        assert!(matches(bare, b"abc"));
        assert!(matches(&bare.replace('+', "-").replace('/', "_"), b"abc"));
        assert!(!matches(&ABC_256.replace('+', "-"), b"abc"));
        assert!(!matches(&format!("{ABC_256}="), b"abc"));
        assert!(matches(&format!("{ABC_256}?a?b"), b"abc"));
    }
}
