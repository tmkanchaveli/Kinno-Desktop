use super::{Cue, LazyLock, Regex, TIMING, entries, split_lines};

static MARKUP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<[/a-z0-9][^>\r\n]*>|\{\\[^}\r\n]*\}").unwrap());
static DRAWING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\p[1-9]").unwrap());

fn plain(raw: &str) -> String {
    let text = MARKUP
        .replace_all(raw, "")
        .replace("\\N", " ")
        .replace("\\n", " ")
        .replace("\\h", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    let mut label = String::new();
    let mut gap = false;
    for c in text.chars() {
        if c.is_whitespace() {
            gap = true;
            continue;
        }
        if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}')
        {
            continue;
        }
        if gap && !label.is_empty() {
            label.push(' ')
        }
        gap = false;
        label.push(c);
    }
    if let Some((at, _)) = label.char_indices().nth(159) {
        label.truncate(at);
        label.push('…');
    }
    label
}

/// Text is for the cue picker only. Keep payloads, style, positioning, and
/// commas in ASS dialogue intact in the original subtitle used for playback.
pub fn lines(body: &str) -> Vec<(Cue, String)> {
    let Some(rows) = split_lines(body) else {
        return vec![];
    };
    let items = entries(&rows);
    let mut result = Vec::new();
    for (i, e) in items.iter().enumerate() {
        let line = rows[e.line];
        let raw = if let Some(field) = e.text_field {
            let Some(text) = line
                .split_once(':')
                .and_then(|(_, s)| s.splitn(field + 1, ',').nth(field))
            else {
                continue;
            };
            if DRAWING.is_match(text) {
                continue;
            }
            text.chars().take(4096).collect::<String>()
        } else {
            if !TIMING.is_match(line) {
                continue;
            }
            let end = items.get(i + 1).map_or(rows.len(), |next| next.line);
            let mut payload = String::new();
            for row in &rows[e.line + 1..end] {
                if row.trim().is_empty() || payload.len() >= 4096 {
                    break;
                }
                payload.extend(row.chars().take(4096 - payload.len()));
                payload.push(' ');
            }
            payload
        };
        let text = plain(&raw);
        if !text.is_empty() {
            result.push((
                Cue {
                    start: e.from.ms,
                    end: e.to.ms,
                },
                text,
            ));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn labels_preserve_dialogue_and_exclude_non_dialogue() {
        let ass = "[Events]\nFormat: Start, End, Style, Text\nDialogue: 0:00:01.00,0:00:02.00,Top,{\\an7}Hi,\\Nthere!\nDialogue: 0:00:04.00,0:00:06.00,Top,{\\p1}m 1 1 l 2 2";
        let srt = "1\r\n00:00:01,000 --> 00:00:02,000\r\n<i>Hi,</i>\r\nthere!\r\n";
        let vtt = "WEBVTT\n\nNOTE later\n00:00.100 --> 00:00.200\ninternal\n\n1\n00:01.000 --> 00:02.000 align:start\n<v Name>Hi, <b>there!</b></v>\n";
        for body in [srt, vtt, ass] {
            assert_eq!(
                lines(body),
                [(
                    Cue {
                        start: 1000,
                        end: 2000
                    },
                    "Hi, there!".into()
                )]
            );
        }
    }

    #[test]
    fn bounded_unicode_labels() {
        let body = format!(
            "00:01.000 --> 00:02.000\n\u{202e}A &amp; B   {}",
            "ა".repeat(9000)
        );
        let entries = lines(&body);
        assert!(entries[0].1.starts_with("A & B ა"));
        assert_eq!(entries[0].1.chars().count(), 160);
        assert!(entries[0].1.ends_with('…'));
    }
}
