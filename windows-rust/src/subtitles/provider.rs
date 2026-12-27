use crate::model::Source;
use serde_json::Value;
use std::io::Read;

pub(super) const MAX_BYTES: u64 = 4 * 1024 * 1024;
pub(super) const INCOMPLETE: &str = "The subtitle is incomplete or too large.";
const ENCODING: &str = "This subtitle needs a different text encoding.";
const FORMAT: &str = "No usable subtitle timings were found.";

fn utf16(raw: &[u8], little: bool) -> Option<String> {
    if !raw.len().is_multiple_of(2) {
        return None;
    }
    let words = raw.chunks_exact(2).map(|b| {
        if little {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        }
    });
    char::decode_utf16(words)
        .collect::<Result<String, _>>()
        .ok()
}

#[cfg(target_os = "macos")]
fn legacy(raw: &[u8], codepage: u32) -> Option<String> {
    encoding_rs::Encoding::for_label(format!("windows-{codepage}").as_bytes())?
        .decode_without_bom_handling_and_without_replacement(raw)
        .map(|text| text.into_owned())
}

#[cfg(windows)]
fn legacy(raw: &[u8], codepage: u32) -> Option<String> {
    use windows_sys::Win32::Globalization::{MB_ERR_INVALID_CHARS, MultiByteToWideChar};
    let len = i32::try_from(raw.len()).ok()?;
    let mut wide = vec![0u16; raw.len()];
    // SAFETY: explicit byte length and output capacity in UTF-16 code units.
    // Only single-byte encodings are passed here. No terminating NUL required.
    let written = unsafe {
        MultiByteToWideChar(
            codepage,
            MB_ERR_INVALID_CHARS,
            raw.as_ptr(),
            len,
            wide.as_mut_ptr(),
            len,
        )
    };
    if written <= 0 {
        return None;
    }
    String::from_utf16(&wide[..written as usize]).ok()
}

fn text(raw: Vec<u8>, charset: &str) -> Option<String> {
    if raw.starts_with(&[0xff, 0xfe]) {
        return utf16(&raw[2..], true);
    }
    if raw.starts_with(&[0xfe, 0xff]) {
        return utf16(&raw[2..], false);
    }
    if let Some(utf8) = raw.strip_prefix(b"\xef\xbb\xbf") {
        return std::str::from_utf8(utf8).ok().map(str::to_owned);
    }
    match charset {
        "utf-16le" => utf16(&raw, true),
        "utf-16be" => utf16(&raw, false),
        "iso-8859-1" | "latin1" => Some(raw.into_iter().map(char::from).collect()),
        _ => {
            if let Some(cp) = charset
                .strip_prefix("windows-")
                .or_else(|| charset.strip_prefix("cp"))
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|cp| (1250..=1258).contains(cp))
            {
                return legacy(&raw, cp);
            }
            // Never guess a code page based on the language or active PC.
            String::from_utf8(raw).ok()
        }
    }
}

pub(super) fn decode(mut raw: Vec<u8>, content_type: &str) -> crate::storage::Result<String> {
    if raw.len() as u64 > MAX_BYTES {
        return Err(INCOMPLETE.into());
    }
    if raw.starts_with(&[0x1f, 0x8b]) {
        let mut expanded = Vec::new();
        flate2::read::MultiGzDecoder::new(raw.as_slice())
            .take(MAX_BYTES + 1)
            .read_to_end(&mut expanded)
            .map_err(|_| INCOMPLETE)?;
        if expanded.len() as u64 > MAX_BYTES {
            return Err(INCOMPLETE.into());
        }
        raw = expanded;
    }
    let mut params = content_type.split(';');
    let mime = params.next().unwrap_or("").trim();
    if mime.contains("mpegurl")
        || matches!(
            mime,
            "text/html"
                | "application/json"
                | "application/xml"
                | "text/xml"
                | "application/zip"
                | "application/dash+xml"
        )
    {
        return Err(FORMAT.into());
    }
    let charset = params
        .find_map(|v| {
            let (k, val) = v.split_once('=')?;
            (k.trim() == "charset").then(|| val.trim().trim_matches(['"', '\'']))
        })
        .unwrap_or("");
    let mut body = text(raw, charset).ok_or(ENCODING)?;
    if body.len() as u64 > MAX_BYTES {
        return Err(INCOMPLETE.into());
    }
    if body.contains('\r') && !body.contains('\n') {
        body = body.replace('\r', "\n")
    }
    let mut rows = body.trim_start().lines();
    let first = rows.next().ok_or(FORMAT)?.trim();
    let recognized = first.split_whitespace().next() == Some("WEBVTT")
        || ["[Script Info]", "[V4+ Styles]", "[V4 Styles]", "[Events]"]
            .iter()
            .any(|tag| first.eq_ignore_ascii_case(tag))
        || super::TIMING.is_match(first)
        || (first.parse::<u32>().is_ok()
            && rows.next().is_some_and(|line| super::TIMING.is_match(line)));
    if !recognized || super::lines(&body).is_empty() {
        return Err(FORMAT.into());
    }
    Ok(body)
}

/// Only compare facts explicitly about the video. File names, hashes and
/// lengths without a video prefix can describe the caption itself. An absent
/// hint is not evidence for or against this release.
pub fn matches_release(source: &Source, metadata: &Value) -> bool {
    let file = |path: &str| {
        path.trim()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_lowercase()
    };
    let mut hash_match = false;
    let mut different_file = false;
    for hints in [metadata, &metadata["behaviorHints"]] {
        if let Some(hash) = hints["videoHash"].as_str().map(str::trim)
            && !hash.is_empty()
            && !source.video_hash.trim().is_empty()
        {
            if !hash.eq_ignore_ascii_case(source.video_hash.trim()) {
                return false;
            }
            hash_match = true;
        }
        let size = &hints["videoSize"];
        if let Some(bytes) = size.as_u64().or_else(|| size.as_str()?.trim().parse().ok())
            && bytes > 0
            && source.video_size > 0
            && bytes != source.video_size
        {
            return false;
        }
        if let Some(name) = hints["videoFilename"].as_str()
            && !name.trim().is_empty()
            && !source.filename.trim().is_empty()
        {
            different_file |= file(name) != file(&source.filename);
        }
    }
    hash_match || !different_file
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    const PREFIX: &str = "1\n00:00:01,000 --> 00:00:02,500\n";
    #[test]
    fn bom_and_named_codepages_are_decoded_without_loss() {
        let line = format!("{PREFIX}ქართული. 日本語. 🌱");
        for little in [true, false] {
            let bytes = std::iter::once(0xfeff)
                .chain(line.encode_utf16())
                .flat_map(|word| {
                    if little {
                        word.to_le_bytes()
                    } else {
                        word.to_be_bytes()
                    }
                })
                .collect();
            assert_eq!(decode(bytes, "text/plain").unwrap(), line);
        }
        assert_eq!(
            decode(format!("\u{feff}{line}").into_bytes(), "").unwrap(),
            line
        );
        let bytes = [PREFIX.as_bytes(), b"\xcf\xf0\xe8\xe2\xe5\xf2"].concat();
        assert_eq!(
            decode(bytes.clone(), "text/plain; charset=\"windows-1251\"").unwrap(),
            format!("{PREFIX}Привет")
        );
        assert!(decode(bytes, "").is_err());
        assert!(decode(vec![0xfe, 0xff, 0x01], "").is_err());
        let western = [PREFIX.as_bytes(), b"caf\xe9 \x80"].concat();
        assert_eq!(
            decode(western, "text/plain; charset=cp1252").unwrap(),
            format!("{PREFIX}café €")
        );
    }
    #[test]
    fn gzip_limit_and_wrong_containers() {
        let gzip = |data: &[u8]| {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            gz.write_all(data).unwrap();
            gz.finish().unwrap()
        };
        let good = format!("{PREFIX}Caption\n");
        assert_eq!(
            decode(gzip(good.as_bytes()), "application/gzip").unwrap(),
            good
        );
        assert!(decode(gzip(&vec![b'a'; MAX_BYTES as usize + 1]), "").is_err());
        for bad in [
            format!("<html>\n{good}</html>"),
            format!("#EXTM3U\n{good}"),
            "1\n00:00:01.000 --> 00:00:02.bad\nHi".to_string(),
            PREFIX.to_string(),
            format!("{good}\0"),
        ] {
            assert!(decode(bad.into_bytes(), "").is_err())
        }
        assert!(decode(good.into_bytes(), "text/html").is_err());
    }
    #[test]
    fn only_a_same_origin_stream_sidecar_receives_stream_headers() {
        use crate::subtitles::{Caption, read};
        use std::{
            io::{BufRead, BufReader},
            net::TcpListener,
            time::Duration,
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let agent = crate::net::client(4);
        let caption = Caption {
            uri: format!("{base}/subtitle"),
            ..Default::default()
        };
        let mut source = Source {
            uri: format!("{base}/movie"),
            headers: vec![("X-Test".into(), "allowed".into())],
            remote: vec![caption.clone()],
            ..Default::default()
        };
        let worker = std::thread::spawn(move || {
            for (status, allow) in [(200, true), (200, false), (200, false), (206, false)] {
                let (mut conn, _) = listener.accept().unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let headers = BufReader::new(&conn)
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|line| !line.is_empty())
                    .collect::<Vec<_>>();
                assert_eq!(
                    headers
                        .iter()
                        .any(|v| v.eq_ignore_ascii_case("x-test: allowed")),
                    allow
                );
                let payload = format!("{PREFIX}Hello");
                write!(&mut conn,"HTTP/1.1 {status} test\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{payload}",payload.len()).unwrap();
            }
        });
        assert!(read(&agent, &source, &caption).is_ok());
        source.remote.clear();
        assert!(read(&agent, &source, &caption).is_ok());
        source.remote.push(caption.clone());
        source.uri = "http://127.0.0.1:1/movie".into();
        assert!(read(&agent, &source, &caption).is_ok());
        assert_eq!(read(&agent, &source, &caption).unwrap_err(), INCOMPLETE);
        worker.join().unwrap();
    }

    #[test]
    fn wrong_cut_is_never_selected_by_matching_language_or_title() {
        let source = Source {
            video_hash: "Abc123".into(),
            video_size: 123456789,
            filename: "Movie.Extended.mkv".into(),
            ..Default::default()
        };
        for wrong in [
            json!({"videoHash":"different", "lang":"en"}),
            json!({"videoSize":"123456788", "videoHash":"ABC123"}),
            json!({"behaviorHints":{"videoHash":"different"}}),
            json!({"videoFilename":"Movie.Theatrical.mkv"}),
            json!({"videoHash":"abc123","behaviorHints":{"videoHash":"other"}}),
        ] {
            assert!(!matches_release(&source, &wrong));
        }
        for valid in [
            json!({"filename":"Caption.srt","hash":"text","size":1500}),
            json!({"behaviorHints":{"videoFilename":"C:\\Title\\movie.extended.MKV"}}),
            json!({"videoHash":"abc123","videoFilename":"Movie.Renamed.mkv"}),
            json!({"videoSize":123456789}),
            json!({}),
        ] {
            assert!(matches_release(&source, &valid));
        }
        assert!(matches_release(
            &Source::default(),
            &json!({"videoHash":"unknown"})
        ));
    }
}
