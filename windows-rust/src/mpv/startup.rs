//! Decode only machine-generated status lines from libmpv's FFmpeg logger.
//! Never pass text controlled by a server or file into the recovery surface.
pub(super) fn status(line: &[u8]) -> Option<u16> {
    let tail = line
        .strip_prefix(b"http: HTTP error ")
        .or_else(|| line.strip_prefix(b"https: HTTP error "))?;
    let digits = tail.get(..3)?;
    if !digits.iter().all(u8::is_ascii_digit)
        || tail.get(3).is_some_and(|byte| !byte.is_ascii_whitespace())
    {
        return None;
    }
    let code = std::str::from_utf8(digits).ok()?.parse().ok()?;
    (400..=599).contains(&code).then_some(code)
}

pub(super) fn message(code: i32, status: Option<u16>) -> String {
    if let Some(http) = status {
        let reason = match http {
            401 | 410 => "This link may have expired. Choose a fresh source.",
            404 => "This video was not found. Choose another source.",
            408 => "The server timed out. Retry or choose another source.",
            429 => "Too many requests. Wait a moment before retrying.",
            500..=599 => "The server is unavailable. Try again later or choose another source.",
            _ => "The server refused playback. Choose another source.",
        };
        return format!("{reason} (HTTP {http})");
    }
    let reason = match code {
        -13 => "Couldn’t open the video. Check the file or connection and try again.",
        -14 => "Couldn’t start audio. Check your output device and try again.",
        -15 => "Couldn’t start video output. Check your display settings and try again.",
        -16 => "No playable audio or video was found. Choose another source.",
        -17 | -18 | -19 => "Unsupported media format. Choose another source.",
        _ => "Playback failed. Try again or choose another source.",
    };
    format!("{reason} (mpv {code})")
}

#[test]
fn only_an_anchored_status_survives_untrusted_messages() {
    for rejected in [
        "https://example.invalid/file?token=HTTP error 403",
        "http: HTTP error 4039",
        "http: HTTP error 403abc",
        "http: HTTP error 200 OK",
        "http: Redirected to HTTP error 403",
        "http: HTTP error 40",
        "HTTP error 428",
    ] {
        assert_eq!(status(rejected.as_bytes()), None)
    }
    let line = b"https: HTTP error 428 sensitive URL and header \xff\n";
    assert_eq!(status(line), Some(428));
    let error = message(-13, status(line));
    assert!(error.contains("HTTP 428") && !error.contains("sensitive"));
    assert!(message(-13, Some(429)).contains("Wait"));
    assert!(message(-14, None).contains("audio"));
    assert!(message(-17, None).contains("format"));
}
