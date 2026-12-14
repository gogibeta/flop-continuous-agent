//! Native Polkadot.js ed25519 keystore unlock + signing (Phase 2).
//!
//! Byte-compatible with the Node bridges (@polkadot/keyring 14.0.3, the
//! version verified live in wowo claim-deps 14 Dec 2026): keystore JSON
//! { encoded: base64(salt32 || N:u32le || p:u32le || r:u32le ||
//! nonce24 || XSalsa20-Poly1305 ct), encoding: { content:
//! ["pkcs8","ed25519"], type: ["scrypt","xsalsa20-poly1305"] } },
//! key = scrypt(password, salt, N, r, p, 64)[0..32], plaintext =
//! PAIR_HDR || secret64(seed||pub) [gen3] or seed32 [gen1/2] ||
//! PAIR_DIV || pub32. SS58 prefix 42. Parity proven Phase 1
//! (rust-native-signing-phase1/): signatures byte-identical to Node.
//!
//! Unlock policy (Phase 2 design choice): per-claim unlock under a
//! process-global lock, NOT keys held for the daemon lifetime.
//! Tradeoff: scrypt N=2^17 costs ~1.2s CPU + ~128MiB transient RAM per
//! unlock; serializing bounds transient RAM to one unlock fleet-wide
//! and keeps each secret resident for seconds instead of forever
//! (a core dump / memory disclosure of the long-lived daemon would
//! otherwise expose all 10 keys at once). Per-shot cost is still far
//! below the Node bridge it replaces (~300MB runtime + its own scrypt
//! unlock per spawn). Password/keystore are re-read per shot, exactly
//! like the bridge, so rotation is picked up without a restart.
//! Poll (receipt status) shots never unlock: they sign nothing.
//!
//! Secrets are never logged. Seed/dk/plaintext/password buffers are
//! scrubbed after use; SigningKey zeroizes on drop (dalek).

use blake2::{Blake2b512, Digest};
use ed25519_dalek::{Signer, SigningKey};
use std::sync::Mutex;
use std::time::Instant;
use xsalsa20poly1305::{aead::Aead, KeyInit, XSalsa20Poly1305};

const PAIR_HDR: [u8; 16] = [48, 83, 2, 1, 1, 48, 5, 6, 3, 43, 101, 112, 4, 34, 4, 32];
const PAIR_DIV: [u8; 5] = [161, 35, 3, 33, 0];
/// scrypt presets @polkadot/util-crypto accepts (ALLOWED_PARAMS), as
/// (N, p, r) — note the on-disk order is N, p, r. Anything else is
/// rejected before scrypt runs (hostile-N memory DoS guard).
const ALLOWED_SCRYPT: [(u32, u32, u32); 6] = [
    (1 << 13, 10, 8),
    (1 << 14, 5, 8),
    (1 << 15, 3, 8),
    (1 << 15, 1, 8),
    (1 << 16, 2, 8),
    (1 << 17, 1, 8),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeystoreError {
    BadJson,
    MissingField(&'static str),
    UnsupportedEncoding,
    BadBase64,
    Truncated,
    BadScryptParams,
    /// AEAD open failed: wrong password or corrupted ciphertext.
    DecryptFailed,
    BadHeader,
    BadDivider,
    PublicKeyMismatch,
}
impl std::fmt::Display for KeystoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for KeystoreError {}

fn scrub(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // volatile-ish: black_box keeps the stores from being elided
        *b = std::hint::black_box(0);
    }
    std::hint::black_box(&*buf);
}

pub struct UnlockedPair {
    signing: SigningKey,
    pub public_key: [u8; 32],
}
impl UnlockedPair {
    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.signing.sign(msg).to_bytes()
    }
    pub fn address_ss58_42(&self) -> String {
        ss58_encode(42, &self.public_key)
    }
}

pub fn ss58_encode(prefix: u8, public_key: &[u8; 32]) -> String {
    assert!(prefix < 64, "single-byte SS58 prefix only");
    let mut payload = Vec::with_capacity(35);
    payload.push(prefix);
    payload.extend_from_slice(public_key);
    let mut h = Blake2b512::new();
    h.update(b"SS58PRE");
    h.update(&payload);
    let hash = h.finalize();
    payload.extend_from_slice(&hash[..2]);
    bs58::encode(payload).into_string()
}

/// Exact faucet claim message from claim-async-faucet.mjs (UTF-8, no wrap).
pub fn faucet_claim_message(genesis: &str, address: &str, nonce: &str) -> String {
    format!("flop-faucet-agent/v1|{genesis}|{address}|{nonce}")
}

/// JS String.prototype.trim semantics: removes WhiteSpace (TAB, VT, FF,
/// SP, NBSP, ZWNBSP/BOM, and Unicode category Zs) plus LineTerminators
/// (LF, CR, LS, PS). Rust str::trim (Pattern_White_Space) misses e.g.
/// U+FEFF and U+00A0 handling differs, so replicate the JS set exactly:
/// the bridge does fs.readFileSync(...).trim() on the password file and
/// a password with edge whitespace must derive the identical key.
pub fn js_trim(s: &str) -> &str {
    fn is_js_ws(c: char) -> bool {
        matches!(c,
            '\u{0009}' | '\u{000A}' | '\u{000B}' | '\u{000C}' | '\u{000D}'
            | '\u{0020}' | '\u{00A0}' | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}'
            | '\u{3000}' | '\u{FEFF}')
    }
    s.trim_matches(is_js_ws)
}

/// Process-global unlock serializer: at most one scrypt unlock (and its
/// ~128MiB transient) in flight fleet-wide.
static UNLOCK_LOCK: Mutex<()> = Mutex::new(());

/// Unlock under the global serializer. Returns (pair, unlock_ms).
/// The password buffer passed in is scrubbed before returning.
pub fn unlock_serialized(
    keystore_json: &str,
    password: &mut String,
) -> Result<(UnlockedPair, u128), KeystoreError> {
    let _guard = UNLOCK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let t = Instant::now();
    let res = unlock_keystore(keystore_json, password);
    let ms = t.elapsed().as_millis();
    scrub(unsafe { password.as_bytes_mut() });
    password.clear();
    res.map(|p| (p, ms))
}

pub fn unlock_keystore(json: &str, password: &str) -> Result<UnlockedPair, KeystoreError> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|_| KeystoreError::BadJson)?;
    let encoded_b64 = v
        .get("encoded")
        .and_then(|x| x.as_str())
        .ok_or(KeystoreError::MissingField("encoded"))?;
    let enc = v.get("encoding").ok_or(KeystoreError::MissingField("encoding"))?;
    let content: Vec<&str> = enc
        .get("content")
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
        .unwrap_or_default();
    let types: Vec<&str> = enc
        .get("type")
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
        .unwrap_or_default();
    // Encrypted ed25519 only. Unencrypted ("none") keystores are refused:
    // silently accepting plaintext keys would be a downgrade path.
    if content != ["pkcs8", "ed25519"] || types != ["scrypt", "xsalsa20-poly1305"] {
        return Err(KeystoreError::UnsupportedEncoding);
    }
    if password.is_empty() {
        return Err(KeystoreError::DecryptFailed);
    }
    let raw = crate::util::base64_decode(encoded_b64).ok_or(KeystoreError::BadBase64)?;
    if raw.len() < 44 + 24 + 16 {
        return Err(KeystoreError::Truncated);
    }
    let salt = &raw[0..32];
    let n = u32::from_le_bytes(raw[32..36].try_into().unwrap());
    let p = u32::from_le_bytes(raw[36..40].try_into().unwrap());
    let r = u32::from_le_bytes(raw[40..44].try_into().unwrap());
    if !ALLOWED_SCRYPT.contains(&(n, p, r)) {
        return Err(KeystoreError::BadScryptParams);
    }
    let log_n = n.trailing_zeros() as u8;
    let params = scrypt::Params::new(log_n, r, p, 64).map_err(|_| KeystoreError::BadScryptParams)?;
    let mut dk = [0u8; 64];
    let scrypt_res = scrypt::scrypt(password.as_bytes(), salt, &params, &mut dk);
    if scrypt_res.is_err() {
        scrub(&mut dk);
        return Err(KeystoreError::BadScryptParams);
    }
    let cipher = XSalsa20Poly1305::new((&dk[..32]).into());
    let nonce = (&raw[44..68]).into();
    let plain_res = cipher.decrypt(nonce, &raw[68..]);
    scrub(&mut dk);
    let mut plain = plain_res.map_err(|_| KeystoreError::DecryptFailed)?;

    let parsed = (|| -> Result<([u8; 32], [u8; 32]), KeystoreError> {
        if plain.len() < PAIR_HDR.len() || plain[..PAIR_HDR.len()] != PAIR_HDR {
            return Err(KeystoreError::BadHeader);
        }
        let rest = &plain[PAIR_HDR.len()..];
        // Gen 3: secret64 || DIV || pub32. Gen 1/2: seed32 || DIV || pub32.
        if rest.len() == 64 + 5 + 32 && rest[64..69] == PAIR_DIV {
            Ok((
                rest[..32].try_into().unwrap(),
                rest[69..101].try_into().unwrap(),
            ))
        } else if rest.len() == 32 + 5 + 32 && rest[32..37] == PAIR_DIV {
            Ok((
                rest[..32].try_into().unwrap(),
                rest[37..69].try_into().unwrap(),
            ))
        } else {
            Err(KeystoreError::BadDivider)
        }
    })();
    let (mut seed, stored_pub) = match parsed {
        Ok(x) => x,
        Err(e) => {
            scrub(&mut plain);
            return Err(e);
        }
    };
    scrub(&mut plain);
    let signing = SigningKey::from_bytes(&seed);
    scrub(&mut seed);
    let public_key = signing.verifying_key().to_bytes();
    if public_key != stored_pub {
        return Err(KeystoreError::PublicKeyMismatch);
    }
    Ok(UnlockedPair { signing, public_key })
}

pub fn hex_encode(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    // Throwaway Phase 1 vector "alpha" (seed = sha256 of a public label,
    // never funded). fixtures/throwaway-keystore.json is that keystore.
    const KS: &str = include_str!("../fixtures/throwaway-keystore.json");
    const PW: &str = "throwaway-pw-alpha";
    const ADDR: &str = "5GEiBYPCARRivT5MkWpZQrgnbVzhM6xskY8nAENe2qAHgJhm";
    const FAUCET_SIG: &str = "677c965109933326a168f6f36bf3c5a7df9b611720512cadcc2207fc766305c53ad7b9cb13afa6dc36c985baaafb34d8475cd71a721d413640f35880f87d8808";

    #[test]
    fn phase1_vector_parity() {
        let pair = unlock_keystore(KS, PW).expect("unlock throwaway");
        assert_eq!(pair.address_ss58_42(), ADDR);
        let msg = faucet_claim_message(crate::faucet::GENESIS_HASH, ADDR, "1760000000000");
        assert_eq!(
            msg,
            format!(
                "flop-faucet-agent/v1|{}|{}|1760000000000",
                crate::faucet::GENESIS_HASH,
                ADDR
            )
        );
        // byte-identical to the Node @polkadot/keyring signature (Phase 1)
        assert_eq!(hex_encode(&pair.sign(msg.as_bytes())), FAUCET_SIG);
    }
    #[test]
    fn negative_unlocks_clean_errors() {
        assert_eq!(
            unlock_keystore(KS, "wrong").err(),
            Some(KeystoreError::DecryptFailed)
        );
        assert_eq!(
            unlock_keystore(KS, "").err(),
            Some(KeystoreError::DecryptFailed)
        );
        assert_eq!(unlock_keystore("not json", PW).err(), Some(KeystoreError::BadJson));
        assert_eq!(
            unlock_keystore("{}", PW).err(),
            Some(KeystoreError::MissingField("encoded"))
        );
        let none_ks = KS.replace("\"scrypt\"", "\"none\"");
        assert_ne!(none_ks, KS);
        assert_eq!(
            unlock_keystore(&none_ks, PW).err(),
            Some(KeystoreError::UnsupportedEncoding),
            "unencrypted keystore refused"
        );
    }
    #[test]
    fn js_trim_matches_node() {
        assert_eq!(js_trim("  pw \n"), "pw");
        assert_eq!(js_trim("\u{FEFF}pw\u{00A0}"), "pw", "BOM/NBSP trimmed like JS");
        assert_eq!(js_trim("\u{2028}pw\u{3000}"), "pw");
        assert_eq!(js_trim("p w"), "p w", "inner space kept");
        assert_eq!(js_trim("pw\u{200B}"), "pw\u{200B}", "ZWSP is not JS whitespace");
    }
    #[test]
    fn serialized_unlock_scrubs_password() {
        let mut pw = PW.to_string();
        let (pair, _ms) = unlock_serialized(KS, &mut pw).expect("unlock");
        assert_eq!(pair.address_ss58_42(), ADDR);
        assert!(pw.is_empty(), "password buffer scrubbed+cleared");
    }
}
