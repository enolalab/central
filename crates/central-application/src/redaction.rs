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
        let begin_after = begin + "-----begin ".len();
        let begin_line_end = lower[begin_after..]
            .find('\n')
            .map_or(lower.len(), |offset| begin_after + offset);
        let Some(pk_offset) = lower[begin_after..begin_line_end].find("private key-----") else {
            // Not a PRIVATE KEY block header on this line; keep scanning after this marker.
            out.push_str(&text[cursor..begin_after]);
            cursor = begin_after;
            continue;
        };
        let header_end = begin_after + pk_offset + "private key-----".len();
        out.push_str(&text[cursor..begin]);
        out.push_str("[redacted private key]");
        let mut scan = header_end;
        let mut found_end = None;
        while let Some(rel_end) = lower[scan..].find("-----end ") {
            let end_start = scan + rel_end;
            let end_after = end_start + "-----end ".len();
            let end_line_end = lower[end_after..]
                .find('\n')
                .map_or(lower.len(), |offset| end_after + offset);
            if let Some(end_pk_offset) = lower[end_after..end_line_end].find("private key-----") {
                found_end = Some(end_after + end_pk_offset + "private key-----".len());
                break;
            }
            scan = end_after;
        }
        if let Some(end_pos) = found_end {
            cursor = end_pos;
            continue;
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

/// Given the index immediately after `=` or `:`, skip horizontal whitespace
/// and return `(value_start, value_end)` to replace with `[redacted]`.
/// When the value opens with `"` or `'`, keep the quotes outside the span
/// and scan until the matching unescaped closing quote or end of line.
fn scan_value_bounds(bytes: &[u8], mut pos: usize) -> Option<(usize, usize)> {
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    if pos >= bytes.len() {
        return None;
    }
    if matches!(bytes[pos], b'"' | b'\'') {
        let quote = bytes[pos];
        pos += 1;
        let start = pos;
        let mut end = pos;
        while end < bytes.len() {
            let b = bytes[end];
            if b == b'\\'
                && end + 1 < bytes.len()
                && (bytes[end + 1] == quote || bytes[end + 1] == b'\\')
            {
                end += 2;
                continue;
            }
            if b == quote || b == b'\n' || b == b'\r' {
                break;
            }
            end += 1;
        }
        return (end > start).then_some((start, end));
    }
    let start = pos;
    let mut end = pos;
    while end < bytes.len()
        && !bytes[end].is_ascii_whitespace()
        && !matches!(bytes[end], b'"' | b'\'' | b',' | b'}')
    {
        end += 1;
    }
    (end > start).then_some((start, end))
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
        let Some((val_start, val_end)) = scan_value_bounds(bytes, pos + 1) else {
            search_from = after_suffix;
            continue;
        };
        out.push_str(&text[cursor..val_start]);
        out.push_str("[redacted]");
        cursor = val_end;
        search_from = val_end;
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
        let Some((val_start, val_end)) = scan_value_bounds(bytes, pos + 1) else {
            search_from = start + key.len();
            continue;
        };
        out.push_str(&text[cursor..val_start]);
        out.push_str("[redacted]");
        cursor = val_end;
        search_from = val_end;
    }
    out.push_str(&text[cursor..]);
    out
}
