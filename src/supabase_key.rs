use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;

pub fn is_public_key(key: &str) -> bool {
    if let Some(suffix) = key.strip_prefix("sb_publishable_") {
        return !suffix.trim().is_empty();
    }

    let mut parts = key.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    if header.is_empty() || signature.is_empty() {
        return false;
    }

    let Ok(payload) = URL_SAFE_NO_PAD.decode(payload) else {
        return false;
    };
    let Ok(claims) = serde_json::from_slice::<Value>(&payload) else {
        return false;
    };
    claims.get("role").and_then(Value::as_str) == Some("anon")
}
