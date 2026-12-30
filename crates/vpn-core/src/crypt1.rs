use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use sha2::{Digest, Sha256};

const A_SLICE: [u8; 32] = [
    0xee, 0x87, 0x6a, 0x06, 0x3a, 0xf7, 0x04, 0xd7, 0xb4, 0x09, 0xf1, 0x91, 0x0d, 0x97, 0x31, 0xcc,
    0x14, 0x19, 0x08, 0x1e, 0xc0, 0x89, 0x93, 0xa0, 0x12, 0x70, 0x55, 0x68, 0x73, 0xe1, 0xef, 0x2d,
];
const B_SLICE: [u8; 32] = [
    0xcf, 0x51, 0x0d, 0xf4, 0x3b, 0x2a, 0xb9, 0x7e, 0xa9, 0x84, 0x78, 0xee, 0xe5, 0xf1, 0xb1, 0xcf,
    0x80, 0xe3, 0xa4, 0x84, 0xfc, 0x93, 0x69, 0x31, 0x6c, 0xcd, 0x87, 0xe5, 0x4b, 0x79, 0x97, 0xb7,
];

pub fn derive_key() -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(b"incydeepcrypt1v2026.06");
    hasher.update(A_SLICE);
    hasher.update(B_SLICE);
    let out = hasher.finalize();
    let mut key = [0u8; 32];
    key.copy_from_slice(&out);
    key
}

pub fn decode_b64_auto(s: &str) -> Result<Vec<u8>, String> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(v) = engine.decode(clean.as_bytes()) {
            return Ok(v);
        }
    }
    let trimmed = clean.trim_end_matches('=');
    URL_SAFE_NO_PAD
        .decode(trimmed.as_bytes())
        .or_else(|_| STANDARD_NO_PAD.decode(trimmed.as_bytes()))
        .map_err(|e| format!("base64 decode failed: {e}"))
}

pub struct CryptLink {
    pub url: String,
    pub name: Option<String>,
}

pub fn decrypt_crypt1(link: &str) -> Result<CryptLink, String> {
    let payload = link
        .strip_prefix("incy://crypt1/")
        .ok_or_else(|| "not a crypt1 link".to_string())?;
    let payload = payload.trim_end_matches('/');
    let wire = URL_SAFE_NO_PAD
        .decode(payload.as_bytes())
        .or_else(|_| URL_SAFE.decode(payload.as_bytes()))
        .map_err(|e| format!("crypt1 payload: {e}"))?;
    if wire.len() < 12 + 16 + 1 {
        return Err("crypt1 payload too short".into());
    }
    let (iv, rest) = wire.split_at(12);
    let key = derive_key();
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
    let plain = cipher
        .decrypt(
            Nonce::from_slice(iv),
            Payload {
                msg: rest,
                aad: &[],
            },
        )
        .map_err(|_| "crypt1: authentication failed".to_string())?;
    let text = String::from_utf8(plain).map_err(|e| e.to_string())?;
    let v: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("crypt1 json: {e}"))?;
    let url = v
        .get("url")
        .and_then(|x| x.as_str())
        .ok_or_else(|| "crypt1: no url".to_string())?
        .to_string();
    let name = v.get("n").and_then(|x| x.as_str()).map(|s| s.to_string());
    Ok(CryptLink { url, name })
}
