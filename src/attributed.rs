//! Minimal, bounds-checked extraction of the plain string from a Messages
//! `attributedBody` blob (an `NSAttributedString` archived with Apple's legacy
//! `typedstream` format).
//!
//! Only the well-known layout is supported: the `NSString` class name, a short
//! run of type bytes ending in `+`, a length prefix (`n`, `0x81 u16le` or
//! `0x82 u32le`) and UTF-8 bytes. Anything else returns `None` so callers emit
//! an explicit "text unavailable" placeholder. Binary data is never returned.

const MARKER: &[u8] = b"NSString";
/// Maximum distance between the class name and the `+` string tag.
const MAX_TAG_SEARCH: usize = 16;
/// Sanity cap on decoded text length (Messages bodies are far smaller).
const MAX_LEN: usize = 16 * 1024 * 1024;

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub fn decode_attributed_body(blob: &[u8]) -> Option<String> {
    let start = find(blob, MARKER)? + MARKER.len();
    let rest = blob.get(start..)?;
    let tag = rest.iter().take(MAX_TAG_SEARCH).position(|&b| b == b'+')?;
    let mut i = tag + 1;
    let first = *rest.get(i)?;
    i += 1;
    let len = match first {
        0x81 => {
            let b = rest.get(i..i + 2)?;
            i += 2;
            u16::from_le_bytes([b[0], b[1]]) as usize
        }
        0x82 => {
            let b = rest.get(i..i + 4)?;
            i += 4;
            u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
        }
        n if n < 0x80 => n as usize,
        _ => return None,
    };
    if len > MAX_LEN {
        return None;
    }
    let bytes = rest.get(i..i.checked_add(len)?)?;
    String::from_utf8(bytes.to_vec()).ok()
}

/// Build a blob in the supported layout (used by tests and fixtures).
pub fn encode_for_tests(text: &str) -> Vec<u8> {
    let mut v = b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@\x84\x84\x84\x12NSAttributedString\x00\x84\x84\x08NSObject\x00\x85\x92\x84\x84\x84\x08".to_vec();
    v.extend_from_slice(MARKER);
    v.extend_from_slice(b"\x01\x94\x84\x01+");
    let bytes = text.as_bytes();
    if bytes.len() < 0x80 {
        v.push(bytes.len() as u8);
    } else if bytes.len() <= u16::MAX as usize {
        v.push(0x81);
        v.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
    } else {
        v.push(0x82);
        v.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    }
    v.extend_from_slice(bytes);
    v.extend_from_slice(b"\x86\x84\x02iI\x01\x05\x92\x84\x84\x84\x0cNSDictionary\x00");
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_short_and_long() {
        for s in [
            "hi",
            "héllo 👋\nline two",
            &"x".repeat(300),
            &"y".repeat(70_000),
        ] {
            assert_eq!(
                decode_attributed_body(&encode_for_tests(s)).as_deref(),
                Some(s)
            );
        }
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(decode_attributed_body(b""), None);
        assert_eq!(decode_attributed_body(b"random bytes"), None);
        assert_eq!(decode_attributed_body(b"NSString\x01+\x50short"), None);
        assert_eq!(decode_attributed_body(b"NSString\x01+\x02\xff\xfe"), None);
        assert_eq!(decode_attributed_body(b"NSString\x01+\x83abc"), None);
    }
}
