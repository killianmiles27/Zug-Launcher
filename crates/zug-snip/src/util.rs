//! Pure helpers shared by placeholders, store and importers (SNIP-02..04).
//!
//! No Win32, no threads, no network: deterministic given the same input.
//! SHA-256, base64, UUID-v4 and the splitmix64 RNG are implemented here
//! instead of adding crates — `crates/zug-snip/Cargo.toml` pre-wires
//! only `chrono` / `rusqlite` / `serde` / `serde_json` / `serde_yaml`
//! plus the workspace crates, and AGENTS.md §2.7 asks for a reason
//! before any new dependency.

/// Splitmix64 PRNG, seeded by the placeholder context so `{random}` and
/// `{uuid}` are deterministic in tests (FakeClock-style, no wall time).
#[derive(Clone, Copy, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// New generator from `seed` (any value; `0` is usable).
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Next 64-bit value.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform value in `min..=max` (inclusive both ends).
    ///
    /// The span is computed in `u128`, so a range wider than `i64`
    /// (`i64::MIN..=i64::MAX` is `2^64` values) neither overflows in
    /// debug builds nor wraps to a zero modulus in release builds. A
    /// range that does not fit in a `u64` cannot exist, so the modulo
    /// is always well defined.
    pub fn next_inclusive(&mut self, min: i64, max: i64) -> i64 {
        if min > max {
            return min;
        }
        let span = (max as i128 - min as i128 + 1) as u128; // 1..=2^64
        let offset = (self.next_u64() as u128) % span;
        // `min as i128 + offset` lies in `min..=max`, i.e. inside `i64`.
        (min as i128 + offset as i128) as i64
    }

    /// RFC 4122 version-4 UUID (`xxxxxxxx-xxxx-4xxx-[89ab]xxx-…`) from
    /// 16 random bytes.
    pub fn next_uuid_v4(&mut self) -> String {
        let mut bytes = [0u8; 16];
        bytes[..8].copy_from_slice(&self.next_u64().to_le_bytes());
        bytes[8..].copy_from_slice(&self.next_u64().to_le_bytes());
        bytes[6] = (bytes[6] & 0x0F) | 0x40;
        bytes[8] = (bytes[8] & 0x3F) | 0x80;
        format!(
            "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
        )
    }
}

/// Lowercase hex SHA-256 of `bytes` (FIPS 180-4, no external crate).
pub fn sha256_hex(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428A_2F98,
        0x7137_4491,
        0xB5C0_FBCF,
        0xE9B5_DBA5,
        0x3956_C25B,
        0x59F1_11F1,
        0x923F_82A4,
        0xAB1C_5ED5,
        0xD807_AA98,
        0x1283_5B01,
        0x2431_85BE,
        0x550C_7DC3,
        0x72BE_5D74,
        0x80DE_B1FE,
        0x9BDC_06A7,
        0xC19B_F174,
        0xE49B_69C1,
        0xEFBE_4786,
        0x0FC1_9DC6,
        0x240C_A1CC,
        0x2DE9_2C6F,
        0x4A74_84AA,
        0x5CB0_A9DC,
        0x76F9_88DA,
        0x983E_5152,
        0xA831_C66D,
        0xB003_27C8,
        0xBF59_7FC7,
        0xC6E0_0BF3,
        0xD5A7_9147,
        0x06CA_6351,
        0x1429_2967,
        0x27B7_0A85,
        0x2E1B_2138,
        0x4D2C_6DFC,
        0x5338_0D13,
        0x650A_7354,
        0x766A_0ABB,
        0x81C2_C92E,
        0x9272_2C85,
        0xA2BF_E8A1,
        0xA81A_664B,
        0xC24B_8B70,
        0xC76C_51A3,
        0xD192_E819,
        0xD699_0624,
        0xF40E_3585,
        0x106A_A070,
        0x19A4_C116,
        0x1E37_6C08,
        0x2748_774C,
        0x34B0_BCB5,
        0x391C_0CB3,
        0x4ED8_AA4A,
        0x5B9C_CA4F,
        0x682E_6FF3,
        0x748F_82EE,
        0x78A5_636F,
        0x84C8_7814,
        0x8CC7_0208,
        0x90BE_FFFA,
        0xA450_6CEB,
        0xBEF9_A3F7,
        0xC671_78F2,
    ];
    let mut h: [u32; 8] = [
        0x6A09_E667,
        0xBB67_AE85,
        0x3C6E_F372,
        0xA54F_F53A,
        0x510E_527F,
        0x9B05_688C,
        0x1F83_D9AB,
        0x5BE0_CD19,
    ];
    let bit_len = (bytes.len() as u64).wrapping_mul(8);
    let mut msg = bytes.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

/// Standard base64 (RFC 4648, with `+`/`/` and `=` padding).
pub fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Percent-encode every byte outside `A-Za-z0-9-_.~` (RFC 3986
/// unreserved set), as `%XX` uppercase hex.
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        let keep = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if keep {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Words of `text`: runs of ASCII alphanumerics, lowercased.
pub fn words_of(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| word.to_ascii_lowercase())
        .collect()
}

/// `some words here` -> `some-words-here`.
pub fn slug(text: &str) -> String {
    words_of(text).join("-")
}

/// `some words here` -> `someWordsHere` (first word lowercased).
pub fn camel_case(text: &str) -> String {
    let words = words_of(text);
    let mut out = String::new();
    for (index, word) in words.iter().enumerate() {
        if index == 0 {
            out.push_str(word);
        } else {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                out.push(first.to_ascii_uppercase());
                out.push_str(chars.as_str());
            }
        }
    }
    out
}

/// `some words here` -> `some_words_here`.
pub fn snake_case(text: &str) -> String {
    words_of(text).join("_")
}

/// Strip HTML tags and collapse whitespace; used for plain-text
/// previews of rich (HTML/RTF) snippet bodies in search rows.
pub fn plain_preview(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix_is_deterministic() {
        let mut a = SplitMix64::new(42);
        let mut b = SplitMix64::new(42);
        assert_eq!(a.next_u64(), b.next_u64());
        assert_eq!(a.next_u64(), b.next_u64());
    }

    #[test]
    fn random_range_is_inclusive_and_bounded() {
        let mut rng = SplitMix64::new(7);
        for _ in 0..200 {
            let value = rng.next_inclusive(1, 6);
            assert!((1..=6).contains(&value));
        }
        assert_eq!(rng.next_inclusive(5, 5), 5);
        assert_eq!(rng.next_inclusive(9, 3), 9);
    }

    #[test]
    fn random_range_handles_the_whole_i64_span() {
        // `(max - min)` used to overflow for wide ranges: debug builds
        // panicked on the arithmetic, release builds wrapped the span to
        // 0 and then panicked dividing by zero.
        let mut rng = SplitMix64::new(11);
        for _ in 0..64 {
            let _ = rng.next_inclusive(i64::MIN, i64::MAX);
        }
        assert_eq!(rng.next_inclusive(i64::MIN, i64::MIN), i64::MIN);
        assert_eq!(rng.next_inclusive(i64::MAX, i64::MAX), i64::MAX);
        for _ in 0..64 {
            let high = rng.next_inclusive(-5, i64::MAX);
            assert!((-5..=i64::MAX).contains(&high));
            let low = rng.next_inclusive(i64::MIN, 5);
            assert!((i64::MIN..=5).contains(&low));
        }
    }

    #[test]
    fn uuid_v4_has_version_and_variant_bits() {
        let mut rng = SplitMix64::new(1);
        for _ in 0..20 {
            let uuid = rng.next_uuid_v4();
            let bytes: Vec<&str> = uuid.split('-').collect();
            assert_eq!(bytes.len(), 5);
            assert_eq!(bytes[0].len(), 8);
            assert!(bytes[2].starts_with('4'), "{uuid}");
            assert!(matches!(bytes[3].chars().next(), Some('8'..='b')), "{uuid}");
        }
    }

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"The quick brown fox jumps over the lazy dog"),
            "d7a8fbb307d7809469ca9abcb0082e4f8d5651e46d3cdb762d02d0bf37c9e592"
        );
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn percent_encode_keeps_unreserved_only() {
        assert_eq!(percent_encode("a b/c?d=e&f"), "a%20b%2Fc%3Fd%3De%26f");
        assert_eq!(percent_encode("Az09-_.~"), "Az09-_.~");
    }

    #[test]
    fn slug_camel_snake_split_on_non_alphanumerics() {
        assert_eq!(slug(" Hello,  World! 123 "), "hello-world-123");
        assert_eq!(camel_case("hello world_example"), "helloWorldExample");
        assert_eq!(snake_case("Hello World--Example"), "hello_world_example");
        assert_eq!(slug(""), "");
        assert_eq!(camel_case("already"), "already");
    }

    #[test]
    fn plain_preview_strips_tags() {
        assert_eq!(plain_preview("<p>hi <b>there</b></p>"), "hi there");
        assert_eq!(plain_preview("no tags"), "no tags");
    }
}
