//! Local legacy release labels, never an executable template language.
//! Input fields are allowlisted. Expressions, expansion and recursion are
//! bounded independently. The result goes to display labels only.
use super::*;
use presentation::Facts;
use std::collections::BTreeMap;

type Fields = BTreeMap<&'static str, Value>;
const DEFAULT_NAME: &str =
    r#"{stream.resolution::exists["{stream.resolution} "||""]}{service.shortName} Instant"#;

fn bytes(size: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = size as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit + 1 < units.len() {
        v /= 1024.0;
        unit += 1
    }
    if v >= 10. || v.fract() == 0. {
        format!("{} {}", v as u64, units[unit])
    } else {
        format!("{v:.1} {}", units[unit])
    }
}
fn duration(t: u64) -> String {
    match t {
        3600.. => format!("{}h {}m", t / 3600, t % 3600 / 60),
        60.. => format!("{}m {}s", t / 60, t % 60),
        _ => format!("{t}s"),
    }
}

fn label(index: usize, tag: &str) -> &str {
    let key = super::presentation::DIMENSIONS[index];
    match (key, tag) {
        (filters::Key::Group, _) => tag,
        (_, "UNKNOWN") => "",
        (filters::Key::Language, _) => tag,
        _ => key
            .options()
            .iter()
            .find_map(|(raw, label)| (*raw == tag).then_some(*label))
            .unwrap_or(""),
    }
}
fn fields(c: &Candidate, provider: Provider, facts: &Facts) -> Fields {
    let d = &c.details;
    let v = &d.parsed;
    let mut values = Fields::new();
    for (name, key) in [
        ("stream.title", "parsed_title"),
        ("stream.year", "year"),
        ("stream.network", "network"),
        ("stream.edition", "edition"),
        ("stream.duration", "duration"),
        ("stream.seasons", "seasons"),
        ("stream.episodes", "episodes"),
        ("stream.folderSize", "folderSize"),
        ("stream.indexer", "indexer"),
    ] {
        values.insert(name, v[key].clone());
    }
    for (i, key) in [
        "stream.resolution",
        "stream.quality",
        "stream.visualTags",
        "stream.audioTags",
        "stream.audioChannels",
        "stream.encode",
        "stream.languages",
        "stream.releaseGroup",
    ]
    .into_iter()
    .enumerate()
    {
        let labels: Vec<_> = facts.tags[i]
            .iter()
            .map(|s| label(i, s))
            .filter(|s| !s.is_empty())
            .collect();
        if !labels.is_empty() {
            values.insert(key, json!(labels));
        }
    }
    let numbers = |key: &str| {
        v[key]
            .as_array()
            .into_iter()
            .flatten()
            .take(32)
            .filter_map(unsigned)
            .collect::<Vec<_>>()
    };
    let seasons = numbers("seasons");
    let episodes = numbers("episodes");
    let coords = d
        .episode
        .map(|(s, e)| (s as u64, e as u64))
        .or_else(|| Some((*seasons.first()?, *episodes.first()?)));
    if let Some((season, episode)) = coords {
        values.insert("stream.season", season.into());
        values.insert("stream.episode", episode.into());
        values.insert(
            "stream.seasonEpisode",
            format!("S{season:02}E{episode:02}").into(),
        );
    }
    for (key, prefix, nums) in [
        ("stream.formattedSeasons", "S", seasons),
        ("stream.formattedEpisodes", "E", episodes),
    ] {
        values.insert(
            key,
            nums.iter()
                .map(|n| format!("{prefix}{n:02}"))
                .collect::<Vec<_>>()
                .join(" | ")
                .into(),
        );
    }
    values.insert("stream.type", "Debrid".into());
    values.insert("stream.library", false.into());
    values.insert("stream.filename", c.filename().into());
    values.insert(
        "service.shortName",
        match provider {
            Provider::Torbox => "TB",
            Provider::Premiumize => "PM",
        }
        .into(),
    );
    values.insert("service.name", provider.label().into());
    values.insert("service.cached", json!(c.cached));
    if facts.size > 0 {
        values.insert("stream.size", facts.size.into());
    }
    values
}

fn tokens<'a>(s: &'a str, sep: &str) -> Vec<&'a str> {
    let mut quote = None;
    let mut escaped = false;
    let mut result = Vec::new();
    let mut start = 0;
    let mut depth = 0;
    for (i, c) in s.char_indices() {
        if i < start {
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        if c == '\\' {
            escaped = true;
            continue;
        }
        if let Some(q) = quote {
            if q == c {
                quote = None
            }
            continue;
        }
        if c == '"' || c == '\'' {
            quote = Some(c);
            continue;
        }
        if c == '(' {
            depth += 1
        }
        if c == ')' {
            depth -= 1
        }
        if depth == 0 && s[i..].starts_with(sep) {
            result.push(s[start..i].trim());
            start = i + sep.len();
        }
    }
    result.push(s[start..].trim());
    result
}

fn unquote(raw: &str) -> String {
    if raw.starts_with('"')
        && raw.ends_with('"')
        && let Ok(s) = serde_json::from_str::<String>(raw)
    {
        return s;
    }
    raw.trim_matches(['"', '\''])
        .replace("\\n", "\n")
        .replace("\\\"", "\"")
}
fn strings(v: &Value) -> Vec<String> {
    let scalar = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(_) | Value::Bool(_) => Some(v.to_string()),
        _ => None,
    };
    if let Some(a) = v.as_array() {
        a.iter().take(64).filter_map(scalar).collect()
    } else {
        scalar(v).into_iter().collect()
    }
}
fn condition(raw: &str, values: &Fields) -> bool {
    tokens(raw, "::or::").iter().any(|group| {
        tokens(group, "::and::").iter().all(|part| {
            let ops = tokens(part, "::");
            let Some(val) = values.get(ops[0]) else {
                return false;
            };
            let parts = strings(val);
            let op = ops.get(1).copied().unwrap_or("exists");
            match op {
                "exists" => parts.iter().any(|s| !s.trim().is_empty()),
                "istrue" => *val == true,
                "isfalse" => *val == false,
                op if op.starts_with('~') => {
                    let needle = op
                        .trim_start_matches('~')
                        .trim_start_matches('=')
                        .trim()
                        .to_lowercase();
                    parts.iter().any(|v| v.to_lowercase().contains(&needle))
                }
                op if op.starts_with('=') => {
                    parts.iter().any(|v| v.eq_ignore_ascii_case(op[1..].trim()))
                }
                _ => ["<=", ">=", "<", ">"].iter().any(|prefix| {
                    let Some((a, b)) = unsigned(val).zip(
                        op.strip_prefix(prefix)
                            .and_then(|n| n.trim().parse::<u64>().ok()),
                    ) else {
                        return false;
                    };
                    match *prefix {
                        "<=" => a <= b,
                        ">=" => a >= b,
                        "<" => a < b,
                        _ => a > b,
                    }
                }),
            }
        })
    })
}

fn expression(raw: &str, values: &Fields, depth: u8) -> Option<String> {
    if let Some((condition_text, branches)) = raw.split_once('[') {
        let options = tokens(branches.strip_suffix(']')?, "||");
        let index = usize::from(!condition(condition_text, values));
        return render(
            &unquote(options.get(index).copied().unwrap_or_default()),
            values,
            depth + 1,
        );
    }
    let ops = tokens(raw, "::");
    let Some(v) = values.get(ops[0]) else {
        return Some(String::new());
    };
    let parts = strings(v);
    let mut result = if matches!(ops[0], "stream.size" | "stream.folderSize") {
        unsigned(v).map(bytes).unwrap_or_default()
    } else {
        parts.join(", ")
    };
    for op in ops.iter().skip(1).take(12) {
        if result.len() > 4096 {
            return None;
        }
        result = match *op {
            "bytes" => unsigned(v).map(bytes).unwrap_or_default(),
            "time" => unsigned(v).map(duration).unwrap_or_default(),
            "upper" => result.to_uppercase(),
            "lower" => result.to_lowercase(),
            "title" => result
                .split_whitespace()
                .map(|s| {
                    let mut it = s.chars();
                    it.next()
                        .map(|c| c.to_uppercase().to_string() + &it.as_str().to_lowercase())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
                .join(" "),
            _ if op.starts_with("join(") => parts.join(&unquote(op[5..].strip_suffix(')')?)),
            _ if op.starts_with("replace(") => {
                let args = tokens(op[8..].strip_suffix(')')?, ",");
                let a = unquote(args.first()?);
                let b = unquote(args.get(1)?);
                if a.is_empty() || result.matches(&a).count() * b.len() > 4096 {
                    return None;
                }
                result.replace(&a, &b)
            }
            _ => result,
        };
    }
    Some(result)
}
fn render(template: &str, values: &Fields, depth: u8) -> Option<String> {
    if depth > 6 || template.len() > 8192 {
        return None;
    }
    let mut out = String::new();
    let mut rest = template;
    while let Some((literal, after)) = rest.split_once('{') {
        out.push_str(literal);
        let mut braces = 1;
        let end = after.char_indices().find_map(|(i, c)| {
            if c == '{' {
                braces += 1
            } else if c == '}' {
                braces -= 1
            }
            (braces == 0).then_some(i)
        })?;
        out.push_str(&expression(&after[..end], values, depth)?);
        if out.len() > 4096 {
            return None;
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    (out.len() <= 4096).then_some(out)
}

pub(super) fn format(p: &Profile, row: &mut Source, provider: Provider, facts: &Facts) {
    let Some(c) = row.debrid.as_ref() else { return };
    let template = p.settings.get(NAME).map_or(DEFAULT_NAME, String::as_str);
    // Unknown cache status must not be presented as instant availability.
    if c.cached.is_none() && template == DEFAULT_NAME && setting(p, DESCRIPTION).is_empty() {
        return;
    }
    let values = fields(c, provider, facts);
    if !(c.cached.is_none() && template == DEFAULT_NAME)
        && let Some(label) = rendered(p, NAME, template, &values)
    {
        row.name = label;
    }
    if let Some(desc) = rendered(p, DESCRIPTION, setting(p, DESCRIPTION), &values) {
        row.detail = desc;
    }
}

pub(super) fn sensitive(p: &Profile, value: &str) -> bool {
    use std::sync::LazyLock;
    static PRIVATE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
        r"(?i)(?:[a-z][a-z0-9+.-]*://|\b(?:https?|javascript|mailto|magnet|torrent|file|data|urn):|\bwww\.|%3a%2f|%3fxt|[?&][a-z0-9._-]+=|\b(?:bearer|basic)\s+\S+|(?:api[-_ ]?key|access[-_ ]?token|client[-_ ]?secret|authorization|cookie|password|refresh[-_ ]?token|passkey|token)\s*[:=]|[a-f0-9]{40,}|\beyJ[\w-]+\.[\w-]+\.[\w-]+)"
    ).expect("static label exclusions")
    });
    PRIVATE.is_match(value)
        || value.contains(['\\', '\u{202e}', '\u{202d}'])
        || value
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\r' | '\n' | '\t'))
        || [
            Provider::Torbox.key(),
            Provider::Premiumize.key(),
            "debrid_real_debrid_api_key",
        ]
        .iter()
        .any(|k| {
            let key = setting(p, k);
            key.len() >= 6 && value.contains(key)
        })
}

fn rendered(p: &Profile, key: &str, template: &str, values: &Fields) -> Option<String> {
    let raw = render(template, values, 0)?;
    if sensitive(p, &raw) {
        return None;
    }
    let result = match key {
        NAME => {
            let single = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if single.chars().count() > 512 {
                return None;
            }
            files::label(&single)
        }
        DESCRIPTION => {
            if raw.lines().count() > 12 || raw.lines().any(|line| line.chars().count() > 512) {
                return None;
            }
            raw.lines()
                .map(files::label)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        }
        _ => return None,
    };
    (!result.is_empty() && !sensitive(p, &result)).then_some(result)
}

/// Render drafts offline with the same release parser, formatter and bounds.
/// Ignore result filters so a restrictive filter cannot hide the sample.
pub fn preview(p: &Profile, key: &str, value: &str) -> Result<String> {
    const ERROR: &str = "Use a shorter template with a visible label and supported fields.";
    if p.needs_pin() {
        return Err(STALE.into());
    }
    if !matches!(key, NAME | DESCRIPTION)
        || value.len() > 8192
        || value.trim().is_empty()
        || sensitive(p, value)
    {
        return Err(ERROR.into());
    }
    let provider = Settings::from_profile(p)
        .provider
        .or_else(|| Provider::parse(setting(p, PREFERRED)))
        .unwrap_or(Provider::Torbox);
    let candidate = Candidate::parse(&json!({"clientResolve":{
        "type":"debrid","service":provider.id(),"isCached":true,"infoHash":"11".repeat(20),
        "filename":"Sample.S01E03.1080p.WEB-DL.HDR.DDP5.1.HEVC-Demo.mkv",
        "season":1,"episode":3,"stream":{"raw":{"size":2147483648u64,
            "indexer":"Example","folderSize":4294967296u64,
            "parsed":{"parsed_title":"Sample","duration":3721,"languages":["eng","ita"],
                      "network":"Studio","edition":"Standard","group":"Demo","year":2026,
                      "seasons":[1],"episodes":[3]}}}
    }}))
    .ok_or(ERROR)?;
    let facts = Facts::parse(&candidate, &Value::Null).ok_or(ERROR)?;
    let sample = fields(&candidate, provider, &facts);
    for (i, _) in value.match_indices('{') {
        let part = &value[i + 1..];
        let field = part.split([':', '[', '}']).next().unwrap_or("").trim();
        if !sample.contains_key(field) {
            return Err(ERROR.into());
        }
    }
    let label = rendered(p, key, value, &sample).ok_or(ERROR)?;
    if label.contains(['{', '}']) || !label.chars().any(char::is_alphanumeric) {
        return Err(ERROR.into());
    }
    Ok(label)
}
