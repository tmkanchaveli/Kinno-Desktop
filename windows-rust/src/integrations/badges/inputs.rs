use serde_json::Value;

// Only plain labels may enter the matcher. In particular, URLs (including
// image URLs), provider IDs, paths, request headers and binge groups are
// not search text. Refuse a suspicious field instead of splitting a secret.
pub(super) fn text(value: &str) -> Option<String> {
    if value.len() > 768
        || value.contains(['/', '\\', '?', '=', '@', '%', '\u{0}'])
        || value.chars().any(|c| (c.is_control() && !c.is_whitespace())
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}'))
    {
        return None;
    }
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = value.to_ascii_lowercase();
    if value.is_empty()
        || [
            "magnet:",
            "file:",
            "data:",
            "http:",
            "https:",
            "token:",
            "authorization",
            "bearer ",
            "cookie:",
            "password:",
            "api-key:",
            "apikey:",
        ]
        .iter()
        .any(|s| lower.contains(s))
        || value
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part.len() >= 32)
    {
        return None;
    }
    Some(value)
}

pub(super) fn push(out: &mut Vec<String>, raw: &str) {
    if out.len() < 24
        && let Some(s) = text(raw)
        && !out.contains(&s)
        && out.iter().map(String::len).sum::<usize>() + s.len() <= 4096
    {
        out.push(s);
    }
}

/// Capture original labels before the source picker replaces the provider's
/// name with a canonical list of release facts. Runtime-only Source field.
pub fn inputs(addon: &str, stream: &Value) -> Vec<String> {
    let resolve = &stream["clientResolve"];
    let raw = &resolve["stream"]["raw"];
    let parsed = &raw["parsed"];
    let mut fields = Vec::new();
    for value in [
        &raw["filename"],
        &resolve["filename"],
        &stream["behaviorHints"]["filename"],
        &stream["debridCacheStatus"]["cachedName"],
        &raw["torrentName"],
        &resolve["torrentName"],
        &stream["name"],
        &stream["title"],
        &stream["description"],
        &parsed["rawTitle"],
        &parsed["parsedTitle"],
        &parsed["resolution"],
        &parsed["quality"],
        &parsed["codec"],
        &parsed["edition"],
    ] {
        if let Some(s) = value.as_str() {
            push(&mut fields, s);
        }
    }
    for field in ["audio", "channels", "hdr"] {
        if let Some(values) = parsed[field].as_array() {
            let joined = values
                .iter()
                .take(16)
                .filter_map(Value::as_str)
                .filter(|s| s.len() <= 64)
                .collect::<Vec<_>>()
                .join(" ");
            push(&mut fields, &joined);
        }
    }
    for value in [
        &parsed["group"],
        &stream["sourceName"],
        &stream["addonName"],
    ] {
        if let Some(s) = value.as_str() {
            push(&mut fields, s);
        }
    }
    push(&mut fields, addon);
    fields
}
