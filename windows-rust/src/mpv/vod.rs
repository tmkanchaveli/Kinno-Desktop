//! One optional adjustment after libmpv has identified a seekable HTTP file.
//! Never request metadata from the origin or wait for a bitrate sample.
const MIB: u64 = 1 << 20;
const MIN: u64 = 8 * MIB;
const DEFAULT: u64 = 50 * MIB;
const MAX: u64 = 100 * MIB;
pub(super) const BACK: &str = "options/demuxer-max-back-bytes";

pub(super) fn rewind_target(mut read: impl FnMut(&str) -> Option<String>) -> Option<u64> {
    // Estimate the ten-second rewind plus three seconds for a preceding
    // keyframe and packet overhead. VBR and long GOPs can still require a seek.
    const SECONDS: f64 = 13.;
    if read("seekable")? != "yes" || read("partially-seekable")? != "no" {
        return None;
    }
    let duration = read("duration")?.parse::<f64>().ok()?;
    if !duration.is_finite() || duration < SECONDS {
        return None;
    }
    let bytes = read("file-size")?.parse::<i64>().ok()?;
    if bytes < MIN as i64 {
        return None;
    }
    let rewind = (bytes as f64 * SECONDS / duration).ceil() as u64;
    // At low rates the default can hold several minutes of history. Allow
    // twice the estimate for bursty sections, without raising the default
    // unless a single rewind would already exceed it.
    let target = if rewind < DEFAULT {
        (2 * rewind).clamp(MIN, DEFAULT)
    } else {
        rewind.min(MAX)
    }
    .next_multiple_of(MIB);
    if target == DEFAULT
        || read("options/cache")? != "auto"
        || read(BACK)?.parse::<u64>().ok()? != DEFAULT
        || read("options/demuxer-max-bytes")?.parse::<u64>().ok()? != 150 * MIB
        || read("options/demuxer-donate-buffer")? != "no"
        || read("options/cache-secs")?.parse::<f64>().ok()? != 30.
    {
        return None;
    }
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(key: &str) -> Option<String> {
        Some(
            match key {
                "seekable" => "yes",
                "partially-seekable" | "options/demuxer-donate-buffer" => "no",
                "duration" => "128.021000",
                "file-size" => "1032312124",
                "options/cache" => "auto",
                BACK => "52428800",
                "options/demuxer-max-bytes" => "157286400",
                "options/cache-secs" => "30.000000",
                _ => return None,
            }
            .into(),
        )
    }

    #[test]
    fn sizes_rewind_from_known_bytes_and_duration_only() {
        let target = |size: i64, seconds: f64| {
            rewind_target(|key| match key {
                "file-size" => Some(size.to_string()),
                "duration" => Some(seconds.to_string()),
                _ => metadata(key),
            })
        };
        assert_eq!(target(1_622_481_883, 6600.), Some(8 * MIB));
        assert_eq!(target(100 << 20, 100.), Some(26 * MIB));
        assert_eq!(target(101 << 20, 100.), Some(27 * MIB));
        assert_eq!(target(200 << 20, 100.), None);
        assert_eq!(target(50 << 20, 13.), None);
        assert_eq!(target(400 << 20, 100.), Some(52 * MIB));
        assert_eq!(target(1_032_312_124, 128.021), Some(100 * MIB));
        assert_eq!(target(i64::MAX, 50.), Some(100 * MIB));
    }

    #[test]
    fn preserves_custom_limits_disabled_cache_and_partial_streams() {
        for (key, value) in [
            ("seekable", "no"),
            ("partially-seekable", "yes"),
            ("options/cache", "no"),
            ("options/cache", "yes"),
            (BACK, "0"),
            (BACK, "104857600"),
            ("options/demuxer-max-bytes", "268435456"),
            ("options/cache-secs", "2.5"),
            ("options/demuxer-donate-buffer", "yes"),
        ] {
            for size in ["1032312124", "33000000"] {
                assert_eq!(
                    rewind_target(|k| match k {
                        "file-size" => Some(size.into()),
                        k if k == key => Some(value.into()),
                        _ => metadata(k),
                    }),
                    None
                );
            }
        }
    }

    #[test]
    fn malformed_or_unavailable_metadata_has_no_effect() {
        for key in ["duration", "file-size"] {
            for value in ["", "N/A", "NaN", "inf", "-1", "0", "8", "9e999", "1.25"] {
                assert_eq!(
                    rewind_target(|k| if k == key {
                        Some(value.into())
                    } else {
                        metadata(k)
                    }),
                    None
                );
            }
        }
    }

    #[test]
    fn interrupted_or_slow_loading_stops_at_first_unavailable_property() {
        let mut count = 0;
        assert_eq!(
            rewind_target(|k| {
                count += 1;
                metadata(k)
            }),
            Some(MAX)
        );
        for stop in 1..=count {
            let mut calls = 0;
            assert_eq!(
                rewind_target(|k| {
                    calls += 1;
                    (calls < stop).then(|| metadata(k)).flatten()
                }),
                None
            );
            assert_eq!(calls, stop);
        }
    }
}
