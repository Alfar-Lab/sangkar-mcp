//! Stateless WebUI session tokens. The password is the key, so there is no session table and no
//! server memory: the token *is* the state.
//!
//! ```text
//! token = "v1." expires_at_unix_seconds "." lower_hex(HMAC_SHA256(password, message))
//! message = "sangkar-session|v1|" expires_at_unix_seconds
//! ```
//!
//! Three consequences follow from the key being the password, and all three are documented for the
//! operator rather than hidden here:
//!
//! - A token cannot be revoked one at a time. There is no record to delete; the only revocation is
//!   changing `SANGKAR_PASSWORD`, which invalidates every token because no MAC can be recomputed.
//! - A token survives a daemon restart for as long as it is unexpired ([`SESSION_TTL_SECS`]), for
//!   the same reason: nothing is stored to lose.
//! - A captured token is an offline password check. Its MAC is a known-plaintext HMAC under the
//!   password, so anyone holding one can test password guesses without touching this server. That
//!   is a property of the format, not a bug in it, and it is why the operator is told to pick a
//!   long random value instead of a memorable one.
//!
//! The password never leaves `config`: minting and verifying are pure functions of it, a refusal
//! answers a fixed string, and [`crate::config::WebUiPassword`]'s `Debug` redacts the value.

use constant_time_eq::constant_time_eq;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

/// How long a minted token stays valid: seven days. One number for the whole product, so the
/// client's re-login prompt and the server's refusal cannot drift apart.
pub const SESSION_TTL_SECS: u64 = 7 * 24 * 60 * 60;

/// The only token layout this build mints and accepts. A future layout gets a new tag, never a
/// reinterpretation of this one, so an old client fails closed instead of being misread.
const VERSION: &str = "v1";

/// What the MAC covers besides the expiry. Included in full, with the version inside it, so a MAC
/// minted for another purpose under the same password cannot be replayed as a session token.
const MAC_CONTEXT: &str = "sangkar-session";

/// `HMAC-SHA256(key, message)`. `new_from_slice` normalises a key longer than the hash's 64-byte
/// block per RFC 2104, which is what makes a long `SANGKAR_PASSWORD` behave as its own digest
/// instead of being silently truncated — the difference RFC 4231's cases 6 and 7 pin.
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    // HMAC accepts a key of any length; the only reason this can fail is a `KeyInit` bound that
    // does not exist for HMAC.
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts a key of any length");
    mac.update(message);
    mac.finalize().into_bytes().into()
}

/// The MAC over one expiry, as both halves of the format need it: the number is formatted once, in
/// the one spelling the token carries.
fn mac_of(password: &str, expires_at: &str) -> [u8; 32] {
    let message = format!("{MAC_CONTEXT}|{VERSION}|{expires_at}");
    hmac_sha256(password.as_bytes(), message.as_bytes())
}

/// A new token and the instant it expires. Saturating, so a clock near `u64::MAX` yields the
/// longest representable life rather than a wrapped one that has already expired.
#[must_use]
pub fn mint(password: &str, now: u64) -> (String, u64) {
    let expires_at = now.saturating_add(SESSION_TTL_SECS);
    let token = format!(
        "{VERSION}.{expires_at}.{}",
        hex(&mac_of(password, &expires_at.to_string()))
    );
    (token, expires_at)
}

/// Whether `token` is this password's, unexpired at `now`, and laid out exactly as [`mint`] writes
/// it. Total: every input answers `true` or `false`, and none of them panics.
#[must_use]
pub fn verify(password: &str, token: &str, now: u64) -> bool {
    let mut fields = token.split('.');
    let (Some(version), Some(expires), Some(mac), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    if version != VERSION {
        return false;
    }
    // 1..=12 digits: never empty, and never wide enough to overflow a `u64`, so the parse below is
    // only ever a conversion. A zero-padded or signed field is refused rather than normalised.
    if expires.is_empty()
        || expires.len() > 12
        || !expires.bytes().all(|digit| digit.is_ascii_digit())
    {
        return false;
    }
    let Ok(expires_at) = expires.parse::<u64>() else {
        return false;
    };
    // A token that expires exactly now is spent: the boundary belongs to the refusal.
    if expires_at <= now {
        return false;
    }
    let Some(claimed) = mac_bytes(mac) else {
        return false;
    };
    // Equal-length slices only: `mac_bytes` answered 32 bytes and the recomputation is 32 bytes.
    constant_time_eq(&claimed, &mac_of(password, expires))
}

/// Whether the supplied password equals the configured one, in time independent of both values.
/// Comparing digests instead of the strings means a short guess and a long guess take the same
/// work, so the comparison leaks neither length nor a matching prefix.
#[must_use]
pub fn password_matches(expected: &str, supplied: &str) -> bool {
    constant_time_eq(
        &Sha256::digest(expected.as_bytes()),
        &Sha256::digest(supplied.as_bytes()),
    )
}

/// Lowercase hex with no separators: the only spelling [`verify`] accepts back.
fn hex(bytes: &[u8; 32]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

/// The inverse of [`hex`], refusing anything that is not exactly 64 lowercase hex characters.
fn mac_bytes(text: &str) -> Option<[u8; 32]> {
    let raw = text.as_bytes();
    if raw.len() != 64 {
        return None;
    }
    let mut bytes = [0_u8; 32];
    for (index, slot) in bytes.iter_mut().enumerate() {
        let high = lower_hex_nibble(raw[index * 2])?;
        let low = lower_hex_nibble(raw[index * 2 + 1])?;
        *slot = (high << 4) | low;
    }
    Some(bytes)
}

fn lower_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWORD: &str = "correct horse battery staple";
    const NOW: u64 = 1_760_000_000;

    #[test]
    fn rfc4231_case_2_is_the_hmac_the_standard_publishes() {
        // RFC 4231 §4.3: a key shorter than the block, so this passes even without normalisation.
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn rfc4231_cases_6_and_7_hash_a_key_longer_than_the_block() {
        // 131 bytes: longer than SHA-256's 64-byte block, so the key must be digested first. A
        // truncating implementation reproduces case 2 and fails both of these.
        let key = [0xaa_u8; 131];
        assert_eq!(
            hex(&hmac_sha256(
                &key,
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        assert_eq!(
            hex(&hmac_sha256(
                &key,
                b"This is a test using a larger than block-size key and a larger than block-size data. The key needs to be hashed before being used by the HMAC algorithm."
            )),
            "9b09ffa71b942fcb27635fbcd5b0e944bfdc63644f0713938a7f51535c3a35e2"
        );
    }

    /// The token with one field replaced, for the tampering cases.
    fn replacing(token: &str, index: usize, value: &str) -> String {
        let mut fields: Vec<&str> = token.split('.').collect();
        fields[index] = value;
        fields.join(".")
    }

    #[test]
    fn a_minted_token_verifies_until_it_expires() {
        let (token, expires_at) = mint(PASSWORD, NOW);
        assert_eq!(expires_at, NOW + SESSION_TTL_SECS);
        let fields: Vec<&str> = token.split('.').collect();
        assert_eq!(fields.len(), 3);
        assert_eq!(fields[0], "v1");
        assert_eq!(fields[1], expires_at.to_string());
        assert_eq!(fields[2].len(), 64);
        assert!(
            fields[2]
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        );

        assert!(verify(PASSWORD, &token, NOW));
        // One second before the expiry is the last instant the token is worth anything.
        assert!(verify(PASSWORD, &token, expires_at - 1));
        assert!(!verify(PASSWORD, &token, expires_at));
        assert!(!verify(PASSWORD, &token, expires_at + 1));
        // Any earlier instant is inside the window, including the epoch itself.
        assert!(verify(PASSWORD, &token, 0));
    }

    #[test]
    fn another_password_does_not_verify_the_token() {
        let (token, _) = mint(PASSWORD, NOW);
        assert!(!verify("correct horse battery stapl", &token, NOW));
        assert!(!verify("", &token, NOW));
        assert!(!verify(&PASSWORD.to_uppercase(), &token, NOW));
    }

    #[test]
    fn a_tampered_expiry_or_mac_is_refused() {
        let (token, expires_at) = mint(PASSWORD, NOW);
        let later = (expires_at + 60).to_string();
        let earlier = (expires_at - 60).to_string();
        assert!(!verify(PASSWORD, &replacing(&token, 1, &later), NOW));
        assert!(!verify(PASSWORD, &replacing(&token, 1, &earlier), NOW));

        let mac = token.split('.').nth(2).unwrap();
        let last = if mac.ends_with('0') { '1' } else { '0' };
        let flipped = format!("{}{last}", &mac[..63]);
        assert!(!verify(PASSWORD, &replacing(&token, 2, &flipped), NOW));
    }

    #[test]
    fn a_token_expiring_exactly_now_is_spent() {
        // The boundary belongs to the refusal: minting at `now` and verifying at the expiry fails.
        let (token, expires_at) = mint(PASSWORD, NOW);
        assert!(!verify(PASSWORD, &token, expires_at));
        assert!(verify(PASSWORD, &token, expires_at - 1));
    }

    #[test]
    fn malformed_tokens_are_refused_without_a_panic() {
        let (token, expires_at) = mint(PASSWORD, NOW);
        let mac = token.split('.').nth(2).unwrap();
        let expiry = expires_at.to_string();
        let cases = [
            String::new(),
            "v1".to_owned(),
            format!("v2.{expiry}.{mac}"),
            format!("V1.{expiry}.{mac}"),
            // Two fields, and four: exactly three is the only shape.
            format!("v1.{expiry}"),
            format!("v1.{expiry}.{mac}.extra"),
            // 13 digits is past the cap, and the rest are not a number at all.
            format!("v1.{}.{mac}", "1".repeat(13)),
            format!("v1.{expiry}0.{mac}"),
            format!("v1.+{expiry}.{mac}"),
            format!("v1.{expiry}x.{mac}"),
            format!("v1..{mac}"),
            // Uppercase hex, a short MAC and a long MAC.
            format!("v1.{expiry}.{}", mac.to_uppercase()),
            format!("v1.{expiry}.{}", &mac[..62]),
            format!("v1.{expiry}.{mac}00"),
            format!("v1.{expiry}.{}", "z".repeat(64)),
        ];
        for token in &cases {
            assert!(!verify(PASSWORD, token, NOW), "{token}");
        }
    }

    #[test]
    fn a_key_longer_than_the_block_signs_and_verifies() {
        // 131 bytes is RFC 4231's oversized key, and the token path has to carry it too: HMAC
        // digests it before use, and a neighbour one byte shorter is a different key.
        let key = "k".repeat(131);
        let (token, _) = mint(&key, NOW);
        assert!(verify(&key, &token, NOW));
        assert!(!verify(&key[..130], &token, NOW));
    }

    #[test]
    fn minting_at_the_clock_ceiling_saturates_instead_of_wrapping() {
        let (token, expires_at) = mint(PASSWORD, u64::MAX);
        assert_eq!(expires_at, u64::MAX);
        // A 20-digit expiry is past the format's 12-digit field, so even this token's own server
        // would refuse it. Unreachable by any real clock; the point is that nothing wraps.
        assert!(!verify(PASSWORD, &token, u64::MAX));
    }

    #[test]
    fn password_matches_compares_values_not_prefixes() {
        assert!(password_matches(PASSWORD, PASSWORD));
        assert!(!password_matches(PASSWORD, ""));
        assert!(!password_matches(PASSWORD, &PASSWORD[..1]));
        assert!(!password_matches(PASSWORD, "correct horse battery staple "));
        // Different lengths compare as digests, so neither side is a prefix walk.
        assert!(!password_matches("short", &"long".repeat(64)));
        assert!(password_matches("", ""));
    }
}
