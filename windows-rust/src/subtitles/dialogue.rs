//! A short audio sample can justify a constant shift, never whole-film drift.
//! Score both phrase onsets and how much speech AND quiet are predicted.
//! Reject competing offsets even if the best one appears to be a good fit.
use super::{Alignment, Cue, Timeline, valid};

pub fn align_dialogue(lines: &[Cue], voice: &[Cue], flexible: bool) -> Option<Alignment> {
    let first = voice.first()?.start;
    let last = voice.last()?.end;
    let span = last.checked_sub(first)?;
    if !(8..=64).contains(&voice.len())
        || !(12_000..=90_000).contains(&span)
        || !voice.iter().copied().all(valid)
        || voice.windows(2).any(|p| p[0].end >= p[1].start)
        || !(8..=50_000).contains(&lines.len())
    {
        return None;
    }
    let speech: i64 = voice.iter().map(|c| c.end - c.start).sum();
    let quiet = span - speech;
    if speech < 4000 || quiet < 2500 {
        return None;
    }
    // Limit work for unusually dense files and merge simultaneous captions.
    const RANGE: i64 = 60_000;
    let mut cues = Vec::<Cue>::new();
    for &c in lines {
        if !valid(c) {
            return None;
        }
        if c.end < first - RANGE || c.start > last + RANGE {
            continue;
        }
        if let Some(prev) = cues.last_mut() {
            if prev.start > c.start {
                return None;
            }
            if prev.end >= c.start {
                prev.end = prev.end.max(c.end);
                continue;
            }
        }
        if cues.len() >= 400 {
            return None;
        }
        cues.push(c);
    }
    // A 50 ms sweep finds the peak. Refit to the median onset difference
    // instead of biasing timing toward captions with longer reading tails.
    let score = |shift: i64, offsets: &mut Vec<i64>| {
        offsets.clear();
        let mut total = 0;
        let mut overlap = 0;
        let mut j = 0;
        let mut onset = 0;
        let mut i = cues.partition_point(|c| c.end + shift < first);
        while let Some(c) = cues.get(i) {
            let a = c.start + shift;
            let b = c.end + shift;
            if a > last {
                break;
            }
            total += b.min(last) - a.max(first);
            while j < voice.len() && voice[j].end <= a {
                j += 1
            }
            for v in &voice[j..] {
                if v.start >= b {
                    break;
                }
                overlap += b.min(v.end) - a.max(v.start);
            }
            while onset < voice.len() && voice[onset].start < a - 320 {
                onset += 1
            }
            if let Some(v) = voice.get(onset)
                && (v.start - a).abs() <= 320
                && v.start < b
            {
                offsets.push(v.start - c.start);
                onset += 1;
            }
            i += 1;
        }
        let recall = overlap as f64 / speech as f64;
        let specificity = 1. - (total - overlap) as f64 / quiet as f64;
        let coverage = offsets.len() as f64 / voice.len() as f64;
        let quality = 0.5 * coverage + 0.25 * (recall + specificity);
        (quality, coverage, recall, specificity)
    };
    let mut offsets = Vec::with_capacity(voice.len());
    let scores = (-RANGE..=RANGE)
        .step_by(50)
        .map(|shift| (shift, score(shift, &mut offsets).0))
        .collect::<Vec<_>>();
    let &(peak, quality) = scores.iter().max_by(|a, b| a.1.total_cmp(&b.1))?;
    if quality < 0.78
        || scores
            .iter()
            .any(|(s, q)| (s - peak).abs() >= 750 && quality - q < 0.11)
    {
        return None;
    }
    score(peak, &mut offsets);
    offsets.sort_unstable();
    let shift = *offsets.get(offsets.len() / 2)?;
    let (_, coverage, recall, specificity) = score(shift, &mut offsets);
    if shift.abs() > RANGE
        || offsets.len() < if flexible { 6 } else { 12 }
        || coverage < if flexible { 0.70 } else { 0.85 }
        || recall < 0.68
        || specificity < 0.50
        || offsets.iter().map(|s| (s - shift).abs()).sum::<i64>() > 150 * offsets.len() as i64
    {
        return None;
    }
    Some(Alignment {
        timeline: Timeline::new(1., shift as f64, &[])?,
        offset_ms: shift as f64,
        scale: 1.,
        matched: offsets.len(),
        coverage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn phrases() -> Vec<Cue> {
        [
            2000, 4100, 5700, 8600, 10500, 14200, 15900, 18800, 20100, 22400, 25100, 29100, 30400,
            32200, 36500,
        ]
        .into_iter()
        .map(|start| Cue {
            start,
            end: start + 850,
        })
        .collect()
    }
    fn shifted(cues: &[Cue], delta: i64) -> Vec<Cue> {
        cues.iter()
            .map(|c| Cue {
                start: c.start + delta,
                end: c.end + delta,
            })
            .collect()
    }
    #[test]
    fn positive_negative_and_short_excerpt_never_stretch() {
        let lines = phrases();
        for shift in [-1150, 0, 4321] {
            let mut voice = shifted(&lines, shift);
            for (i, c) in voice.iter_mut().enumerate() {
                c.start += [50, 0, -40][i % 3];
                c.end -= 120;
            }
            let fit = align_dialogue(&lines, &voice, false).unwrap();
            assert_eq!((fit.offset_ms, fit.scale), (shift as f64, 1.));
            assert!(align_dialogue(&lines, &voice[3..13], true).is_some());
            assert!(align_dialogue(&lines, &voice[3..13], false).is_none());
        }
    }
    #[test]
    fn no_shift_for_sparse_continuous_or_repeated_audio() {
        let lines = phrases();
        for audio in [
            &lines[..0],
            &lines[..6],
            &[Cue {
                start: 1000,
                end: 25000,
            }],
        ] {
            assert!(align_dialogue(&lines, audio, true).is_none());
        }
        let rhythm: Vec<_> = (1..=15)
            .map(|i| Cue {
                start: i * 2000,
                end: i * 2000 + 1000,
            })
            .collect();
        assert!(align_dialogue(&rhythm, &rhythm, true).is_none());
        assert!(align_dialogue(&lines, &rhythm, true).is_none());
        let doubled = [lines.clone(), shifted(&lines, 43000)].concat();
        assert!(align_dialogue(&doubled, &lines, true).is_none());
    }
}
