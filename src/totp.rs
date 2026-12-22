//! RFC 6238 time-based one-time passwords (HMAC-SHA1, 6 digits, 30 s), as used by Google Authenticator, Authy, 1Password, etc.
use argon2::password_hash::rand_core::{OsRng, RngCore};
use hmac::{Hmac, Mac};
use sha1::Sha1;

const B32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32_encode(data: &[u8]) -> String {
    let (mut out, mut buf, mut bits) = (String::new(), 0u32, 0u32);
    for &b in data {
        buf = (buf << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            out.push(B32[((buf >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
        buf &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(B32[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn base32_decode(s: &str) -> Option<Vec<u8>> {
    let (mut out, mut buf, mut bits) = (Vec::new(), 0u32, 0u32);
    for c in s.chars().filter(|c| *c != '=' && !c.is_whitespace()) {
        let v = B32
            .iter()
            .position(|&x| x as char == c.to_ascii_uppercase())? as u32;
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            out.push((buf >> (bits - 8)) as u8);
            bits -= 8;
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// The code for one time step, reduced modulo `modulus` (10^6 for the usual 6 digits).
pub fn code_at(secret: &[u8], step: u64, modulus: u32) -> u32 {
    let mut mac = Hmac::<Sha1>::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(&step.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let o = (h[19] & 0x0f) as usize;
    let bin = ((h[o] as u32 & 0x7f) << 24)
        | ((h[o + 1] as u32) << 16)
        | ((h[o + 2] as u32) << 8)
        | h[o + 3] as u32;
    bin % modulus
}

/// Checks a 6-digit code against the current step and one step either side (clock drift). Returns the matched step,
/// which must be greater than `last_step` so each code works once.
pub fn verify(secret_b32: &str, code: &str, now_secs: u64, last_step: i64) -> Option<i64> {
    if code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let want: u32 = code.parse().ok()?;
    let secret = base32_decode(secret_b32)?;
    let now_step = (now_secs / 30) as i64;
    [-1i64, 0, 1]
        .into_iter()
        .map(|d| now_step + d)
        .find(|&s| s > last_step && s >= 0 && code_at(&secret, s as u64, 1_000_000) == want)
}

pub fn new_secret() -> String {
    let mut b = [0u8; 20];
    OsRng.fill_bytes(&mut b);
    base32_encode(&b)
}

fn pct(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub fn otpauth_uri(secret: &str, username: &str) -> String {
    format!(
        "otpauth://totp/ERP:{}?secret={secret}&issuer=ERP&algorithm=SHA1&digits=6&period=30",
        pct(username)
    )
}

/// Ten one-time recovery codes, 50 bits each, shown as XXXXX-XXXXX.
pub fn new_recovery_codes() -> Vec<String> {
    (0..10)
        .map(|_| {
            let mut b = [0u8; 8];
            OsRng.fill_bytes(&mut b);
            let s = base32_encode(&b)[..10].to_string();
            format!("{}-{}", &s[..5], &s[5..])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    // RFC 6238 appendix B, SHA-1 vectors: secret is ASCII "12345678901234567890", 8-digit codes.
    #[test]
    fn rfc6238_vectors() {
        let secret = b"12345678901234567890";
        for (t, want) in [
            (59u64, 94287082u32),
            (1111111109, 7081804),
            (1111111111, 14050471),
            (1234567890, 89005924),
            (2000000000, 69279037),
            (20000000000, 65353130),
        ] {
            assert_eq!(code_at(secret, t / 30, 100_000_000), want, "T={t}");
        }
    }
    #[test]
    fn base32_roundtrip_and_known() {
        assert_eq!(
            base32_encode(b"12345678901234567890"),
            "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"
        ); // RFC 4648 / RFC 6238 secret
        for n in 0..40 {
            let v: Vec<u8> = (0..n as u8)
                .map(|i| i.wrapping_mul(37).wrapping_add(11))
                .collect();
            assert_eq!(base32_decode(&base32_encode(&v)).unwrap(), v);
        }
        assert_eq!(
            base32_decode("gezd gnbv").unwrap(),
            base32_decode("GEZDGNBV").unwrap()
        );
        assert!(base32_decode("not base32!").is_none());
    }
    #[test]
    fn verify_window_and_replay() {
        let s = base32_encode(b"12345678901234567890");
        let now = 1_700_000_000u64;
        let step = (now / 30) as i64;
        let code = format!(
            "{:06}",
            code_at(b"12345678901234567890", step as u64, 1_000_000)
        );
        assert_eq!(verify(&s, &code, now, 0), Some(step));
        assert_eq!(
            verify(&s, &code, now + 30, 0),
            Some(step),
            "one step of drift is allowed"
        );
        assert_eq!(
            verify(&s, &code, now + 90, 0),
            None,
            "three steps away is not"
        );
        assert_eq!(
            verify(&s, &code, now, step),
            None,
            "same code twice is refused"
        );
        assert_eq!(verify(&s, "12345", now, 0), None);
        assert_eq!(verify(&s, "12345a", now, 0), None);
    }
    #[test]
    fn recovery_codes_look_right() {
        let c = new_recovery_codes();
        assert_eq!(c.len(), 10);
        assert!(c.iter().all(|x| x.len() == 11 && x.as_bytes()[5] == b'-'));
        assert_eq!(c.iter().collect::<std::collections::HashSet<_>>().len(), 10);
    }
    #[test]
    fn uri_escapes_username() {
        assert_eq!(
            otpauth_uri("ABC", "a b&c"),
            "otpauth://totp/ERP:a%20b%26c?secret=ABC&issuer=ERP&algorithm=SHA1&digits=6&period=30"
        );
    }
}
