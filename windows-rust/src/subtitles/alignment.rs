//! Estimate a single clock transform shared by the whole title. Prefer no
//! suggestion over matching another cut, regular song lyrics or an intro.
use super::{Cue, Timeline, valid};

#[derive(Clone, Debug)]
pub struct Alignment {
    pub timeline: Timeline,
    pub offset_ms: f64,
    pub scale: f64,
    pub matched: usize,
    pub coverage: f64,
}

fn starts(input: &[Cue]) -> Option<Vec<f64>> {
    if !(8..=12_000).contains(&input.len()) || input.iter().any(|c| !valid(*c)) {
        return None;
    }
    let mut times = input.iter().map(|c| c.start).collect::<Vec<_>>();
    times.sort_unstable();
    times.dedup();
    if times.len() < 8 || times.last()? - times[0] < 30_000 {
        return None;
    }
    Some(times.into_iter().map(|t| t as f64).collect())
}

// The Kotlin sampled reference matcher uses 250 ms votes within three
// minutes and compares separated candidates. Bound votes on dense files.
fn seeds(target: &[f64], reference: &[f64], scale: f64) -> Vec<f64> {
    let mut bins = [0_u32; 1441];
    for t in target.iter().step_by(target.len().div_ceil(320)) {
        let expected = t * scale;
        let low = reference.partition_point(|v| *v < expected - 180_000.);
        let high = reference.partition_point(|v| *v <= expected + 180_000.);
        if high - low > 720 {
            return vec![];
        }
        for r in &reference[low..high] {
            let bin = ((r - expected) / 250.).round() as i32 + 720;
            bins[bin as usize] += 1;
        }
    }
    let mut votes = bins
        .iter()
        .enumerate()
        .filter(|(_, n)| **n >= 2)
        .collect::<Vec<_>>();
    votes.sort_unstable_by_key(|(_, n)| std::cmp::Reverse(**n));
    let mut offsets = Vec::<f64>::new();
    for (i, _) in votes {
        let candidate = (i as f64 - 720.) * 250.;
        if offsets.iter().all(|n| (candidate - n).abs() >= 3000.) {
            offsets.push(candidate);
            if offsets.len() == 12 {
                break;
            }
        }
    }
    offsets
}

fn pairs(
    target: &[f64],
    reference: &[f64],
    scale: f64,
    offset: f64,
    tolerance: f64,
) -> Vec<(f64, f64)> {
    let mut j = 0;
    let mut matches = vec![];
    for &t in target {
        if j >= reference.len() {
            break;
        }
        let expected = t * scale + offset;
        while j + 1 < reference.len()
            && (reference[j + 1] - expected).abs() < (reference[j] - expected).abs()
        {
            j += 1
        }
        if (reference[j] - expected).abs() <= tolerance {
            matches.push((t, reference[j]));
            j += 1;
        }
    }
    matches
}

fn fit(pairs: &[(f64, f64)]) -> Option<(f64, f64)> {
    let n = pairs.len() as f64;
    if n < 8. {
        return None;
    }
    let x = pairs.iter().map(|a| a.0).sum::<f64>() / n;
    let y = pairs.iter().map(|a| a.1).sum::<f64>() / n;
    let cov = pairs.iter().map(|(a, b)| (a - x) * (b - y)).sum::<f64>();
    let var = pairs.iter().map(|(a, _)| (a - x).powi(2)).sum::<f64>();
    let scale = cov / var;
    let offset = y - scale * x;
    ((0.94..=1.06).contains(&scale) && offset.abs() <= 180_000.).then_some((scale, offset))
}

/// Return a correction from provider times to the independently selected
/// reference. Never use the configured manual delay as a timing reference.
pub fn align(target: &[Cue], reference: &[Cue]) -> Option<Alignment> {
    let target = starts(target)?;
    let reference = starts(reference)?;
    let total = target.len().max(reference.len()) as f64;
    let first = target[0];
    let last = *target.last()?;
    let span = last - first;
    let mut candidates = vec![];
    let ratio = (reference.last()? - reference[0]) / span;
    // Common 23.976/24/25 fps conversions plus a span-derived seed. Refine
    // in both dimensions so one missing line does not shift later lines.
    for seed in [
        1.,
        1.001,
        1. / 1.001,
        24. / 25.,
        25. / 24.,
        24000. / 25025.,
        25025. / 24000.,
        ratio,
    ] {
        if !(0.94..=1.06).contains(&seed) {
            continue;
        }
        for shift in seeds(&target, &reference, seed) {
            let rough = pairs(&target, &reference, seed, shift, 900.);
            if rough.len() as f64 / total < 0.55 {
                continue;
            }
            let Some((scale, offset)) = fit(&rough) else {
                continue;
            };
            let fine = pairs(&target, &reference, scale, offset, 450.);
            let Some((scale, offset)) = fit(&fine) else {
                continue;
            };
            let matched = pairs(&target, &reference, scale, offset, 400.);
            let coverage = matched.len() as f64 / total;
            if matched.len() < 8 || coverage < 0.60 {
                continue;
            }
            // Require support on both clocks. A cut can retain a near
            // perfect opening while the last reel no longer matches.
            let supported = |clock: &[f64], target_clock: bool| {
                let span = clock[clock.len() - 1] - clock[0];
                let segment = |t: f64| (((t - clock[0]) / span * 3.) as usize).min(2);
                let mut hits = [0usize; 3];
                let mut counts = [0usize; 3];
                for &t in clock {
                    counts[segment(t)] += 1
                }
                for &(t, r) in &matched {
                    hits[segment(if target_clock { t } else { r })] += 1
                }
                (0..3).all(|i| hits[i] > 0 && hits[i] * 5 >= counts[i] * 3)
            };
            if !supported(&target, true) || !supported(&reference, false) {
                continue;
            }
            let error = matched
                .iter()
                .map(|(t, r)| (r - (t * scale + offset)).abs())
                .sum::<f64>()
                / matched.len() as f64;
            if error > 180. {
                continue;
            }
            let quality = coverage - error / 2000.;
            candidates.push((
                quality,
                Alignment {
                    timeline: Timeline::new(scale, offset, &[])?,
                    offset_ms: offset,
                    scale,
                    matched: matched.len(),
                    coverage,
                },
            ));
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (quality, best) = candidates.first()?;
    if best.coverage < 0.68 {
        return None;
    }
    for (q, other) in &candidates[1..] {
        if quality - q >= 0.08 {
            break;
        }
        if [first, last].iter().any(|t| {
            ((best.scale - other.scale) * t + best.offset_ms - other.offset_ms).abs() >= 1000.
        }) {
            return None;
        }
    }
    Some(best.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cues(times: impl Iterator<Item = i64>) -> Vec<Cue> {
        times
            .map(|start| Cue {
                start,
                end: start + 900,
            })
            .collect()
    }
    fn conversation() -> Vec<Cue> {
        cues((0..80).map(|i| 15_000 + i * 4600 + (i * i * 791) % 3559))
    }
    #[test]
    fn recover_positive_and_negative_delay_and_drift() {
        let source = conversation();
        for (scale, offset) in [
            (1., -2500.),
            (1., 8400.),
            (1.001, 620.),
            (25. / 24., -1110.),
            (1.015, 1800.),
        ] {
            let reference = cues(
                source
                    .iter()
                    .map(|c| (c.start as f64 * scale + offset).round() as i64),
            );
            let found = align(&source, &reference).unwrap();
            assert!((found.scale - scale).abs() < 0.00001);
            assert!((found.offset_ms - offset).abs() < 1.);
            assert_eq!(found.matched, 80);
            // Target and reference stamps are independently rounded to ms.
            assert!(
                found
                    .timeline
                    .map(source[77].start, false)
                    .abs_diff(reference[77].start)
                    <= 1
            );
        }
    }
    #[test]
    fn missing_extra_and_out_of_order_cues() {
        let source = conversation();
        let mut reference = cues(
            source
                .iter()
                .filter(|x| x.start % 5 != 0)
                .map(|x| x.start + 2300),
        );
        reference.reverse();
        let found = align(&source, &reference).unwrap();
        assert!((found.offset_ms - 2300.).abs() < 1.);
        assert!(found.coverage < 1.);
    }
    #[test]
    fn incomplete_wrong_and_periodic_references_fail_closed() {
        let source = conversation();
        assert!(align(&source[..7], &source).is_none());
        assert!(align(&source, &source[..39]).is_none());
        let other = cues((0..80).map(|i| i * 5400 + i * 421 % 2615));
        assert!(align(&source, &other).is_none());
        let periodic = cues((0..60).map(|i| i * 4000));
        assert!(align(&periodic, &periodic).is_none());
        let cut = cues(
            source
                .iter()
                .enumerate()
                .map(|(i, c)| c.start + if i < 55 { 0 } else { 18_000 }),
        );
        assert!(align(&source, &cut).is_none());
    }
}
