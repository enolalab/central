//! Secret redaction and sensitive-path classification shared across drift
//! handovers and API read models.

use central_domain::normalize_path;

/// Scrub bearer tokens, `PRIVATE KEY` blocks, `*_KEY=`/`*_SECRET=`/`*_TOKEN=`
/// assignments, and common secret-shaped key/value pairs from free text.
/// Credential answers are never stored in durable state, so this is defense
/// in depth, not the primary control.
pub fn redact_text(text: &str) -> String {
    let mut out = scrub_private_key_blocks(text);
    for marker in ["Bearer ", "bearer ", "BEARER "] {
        out = scrub_after_marker(&out, marker);
    }
    for suffix in ["_key", "_secret", "_token"] {
        out = scrub_suffixed_env_value(&out, suffix);
    }
    for key in ["secret", "token", "password", "api_key", "apikey"] {
        out = scrub_key_value(&out, key);
    }
    out
}

/// Returns `true` when `path`'s basename matches a sensitive credential/key
/// pattern whose diff body must be withheld from handovers.
pub fn is_sensitive_path(path: &str) -> bool {
    let norm = normalize_path(path);
    let base = norm
        .rsplit('/')
        .next()
        .unwrap_or(norm.as_str())
        .to_ascii_lowercase();
    if base.is_empty() {
        return false;
    }
    base.starts_with(".env")
        || base.ends_with(".pem")
        || base.ends_with(".key")
        || base.starts_with("id_rsa")
        || base.ends_with(".p12")
        || base.ends_with(".pfx")
        || base.starts_with("credentials")
}

fn scrub_private_key_blocks(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(rel_begin) = lower[cursor..].find("-----begin ") {
        let begin = cursor + rel_begin;
        let header_end_rel = match lower[begin..].find("-----") {
            Some(_) => lower[begin + "-----begin ".len()..].find("private key-----"),
            None => None,
        };
        let Some(pk_offset) = header_end_rel else {
            // Not a PRIVATE KEY block header; keep scanning after this marker.
            let next = begin + "-----begin ".len();
            out.push_str(&text[cursor..next]);
            cursor = next;
            continue;
        };
        let header_end = begin + "-----begin ".len() + pk_offset + "private key-----".len();
        out.push_str(&text[cursor..begin]);
        out.push_str("[redacted private key]");
        if let Some(rel_end) = lower[header_end..].find("-----end ") {
            let end_start = header_end + rel_end;
            if let Some(end_pk_offset) = lower[end_start + "-----end ".len()..].find("private key-----") {
                cursor = end_start + "-----end ".len() + end_pk_offset + "private key-----".len();
                continue;
            }
        }
        // Truncated block with no closing END marker: scrub to end of input.
        return out;
    }
    out.push_str(&text[cursor..]);
    out
}

fn scrub_after_marker(text: &str, marker: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(marker) {
        out.push_str(&rest[..pos + marker.len()]);
        rest = &rest[pos + marker.len()..];
        let end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
        if end > 0 {
            out.push_str("[redacted]");
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

fn scrub_suffixed_env_value(text: &str, suffix: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut search_from = 0;
    while let Some(found) = lower[search_from..].find(suffix) {
        let start = search_from + found;
        let after_suffix = start + suffix.len();
        // Ensure at least one identifier character precedes `_key`/`_secret`/`_token`
        // or the suffix itself starts a token.
        let mut pos = after_suffix;
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= bytes.len() || bytes[pos] != b'=' {
            search_from = after_suffix;
            continue;
        }
        pos += 1;
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t' | b'"' | b'\'') {
            pos += 1;
        }
        let mut end = pos;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(bytes[end], b'"' | b'\'' | b',' | b'}')
        {
            end += 1;
        }
        if end == pos {
            search_from = after_suffix;
            continue;
        }
        out.push_str(&text[cursor..pos]);
        out.push_str("[redacted]");
        cursor = end;
        search_from = end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn scrub_key_value(text: &str, key: &str) -> String {
    // ASCII-lowercase keeps byte offsets identical to `text`.
    let lower = text.to_ascii_lowercase();
    let mut out = String::new();
    let mut cursor = 0;
    let mut search_from = 0;
    while let Some(found) = lower[search_from..].find(key) {
        let start = search_from + found;
        let mut pos = start + key.len();
        let bytes = text.as_bytes();
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t' | b'"' | b'\'') {
            pos += 1;
        }
        if pos >= bytes.len() || !matches!(bytes[pos], b'=' | b':') {
            search_from = start + key.len();
            continue;
        }
        pos += 1;
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t' | b'"' | b'\'') {
            pos += 1;
        }
        let mut end = pos;
        while end < bytes.len()
            && !bytes[end].is_ascii_whitespace()
            && !matches!(bytes[end], b'"' | b'\'' | b',' | b'}')
        {
            end += 1;
        }
        if end == pos {
            search_from = start + key.len();
            continue;
        }
        out.push_str(&text[cursor..pos]);
        out.push_str("[redacted]");
        cursor = end;
        search_from = end;
    }
    out.push_str(&text[cursor..]);
    out
}
