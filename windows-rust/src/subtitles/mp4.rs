//! ISO BMFF subtitle index. Use sample tables only; payloads stay in mdat.
//! Unknown text handlers still occupy their original subtitle ordinal.
use super::{Cue, ranges::Reader, valid};
type Kind = [u8; 4];
const MAX_SAMPLES: usize = 100_000;

fn word(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}
fn long(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(data.get(at..at + 8)?.try_into().ok()?))
}

fn header(data: &[u8], remaining: u64) -> Option<(Kind, u64, u64)> {
    let kind = data.get(4..8)?.try_into().ok()?;
    let (head, size) = match word(data, 0)? {
        0 => (8, remaining),
        1 => (16, long(data, 8)?),
        n => (8, u64::from(n)),
    };
    (head <= size && size <= remaining).then_some((kind, head, size))
}
fn children(mut data: &[u8]) -> Option<Vec<(Kind, &[u8])>> {
    let mut items = Vec::new();
    while !data.is_empty() {
        if items.len() >= 4096 {
            return None;
        }
        let (kind, head, size) = header(data, data.len() as u64)?;
        items.push((kind, &data[head as usize..size as usize]));
        data = &data[size as usize..];
    }
    Some(items)
}
fn get<'a>(items: &[(Kind, &'a [u8])], kind: &Kind) -> Option<&'a [u8]> {
    items.iter().find_map(|(k, v)| (k == kind).then_some(*v))
}
fn timescale(data: &[u8]) -> Option<i64> {
    let offset = match *data.first()? {
        0 => 12,
        1 => 20,
        _ => return None,
    };
    word(data, offset).filter(|n| *n > 0).map(i64::from)
}

fn sizes(stbl: &[(Kind, &[u8])]) -> Option<Vec<u32>> {
    let standard = get(stbl, b"stsz");
    let compact = get(stbl, b"stz2");
    if standard.is_some() == compact.is_some() {
        return None;
    }
    let data = standard.or(compact)?;
    let count = word(data, 8)? as usize;
    if !(1..=MAX_SAMPLES).contains(&count) {
        return None;
    }
    let width = if standard.is_some() {
        let fixed = word(data, 4)?;
        if fixed > 0 {
            return Some(vec![fixed; count]);
        }
        32
    } else {
        data[7]
    };
    let data = &data[12..];
    (0..count)
        .map(|i| match width {
            4 => Some(u32::from(
                (data.get(i / 2)? >> (if i % 2 == 0 { 4 } else { 0 })) & 15,
            )),
            8 => Some(u32::from(*data.get(i)?)),
            16 => Some(u32::from(u16::from_be_bytes(
                data.get(i * 2..i * 2 + 2)?.try_into().ok()?,
            ))),
            32 if standard.is_some() => word(data, i * 4),
            _ => None,
        })
        .collect()
}

/// Establish that every indexed sample is represented by a real bounded
/// chunk in this version of the file. Do not accept truncated indexes.
fn chunks(stbl: &[(Kind, &[u8])], sizes: &[u32], file_len: u64) -> Option<()> {
    let stsc = get(stbl, b"stsc")?;
    let short = get(stbl, b"stco");
    let wide = get(stbl, b"co64");
    if short.is_some() == wide.is_some() {
        return None;
    }
    let offsets = short.or(wide)?;
    let count = word(offsets, 4)? as usize;
    let runs = word(stsc, 4)? as usize;
    if count > sizes.len() || runs == 0 || runs > count || word(stsc, 8)? != 1 {
        return None;
    }
    let (mut i, mut run) = (0usize, 0usize);
    for chunk in 0..count {
        if run + 1 < runs {
            let next = word(stsc, 8 + (run + 1) * 12)? as usize;
            if next < chunk + 1 {
                return None;
            }
            if next == chunk + 1 {
                run += 1
            }
        }
        let n = word(stsc, 12 + run * 12)? as usize;
        if n == 0 || word(stsc, 16 + run * 12)? != 1 {
            return None;
        }
        let offset = if short.is_some() {
            u64::from(word(offsets, 8 + 4 * chunk)?)
        } else {
            long(offsets, 8 + 8 * chunk)?
        };
        let bytes = sizes
            .get(i..i + n)?
            .iter()
            .map(|n| u64::from(*n))
            .sum::<u64>();
        if offset.checked_add(bytes)? > file_len {
            return None;
        }
        i += n;
    }
    (i == sizes.len() && run + 1 == runs).then_some(())
}

fn runs(data: &[u8], total: usize, composition: bool) -> Option<Vec<i64>> {
    let count = word(data, 4)? as usize;
    let version = data[0];
    if count > total || version > u8::from(composition) {
        return None;
    }
    let mut result = Vec::with_capacity(total);
    for i in 0..count {
        let n = word(data, 8 + i * 8)? as usize;
        let raw = word(data, 12 + i * 8)?;
        if n == 0 || n > total - result.len() {
            return None;
        }
        let delta = if version == 1 {
            i64::from(raw as i32)
        } else {
            i64::from(raw)
        };
        result.resize(result.len() + n, delta);
    }
    (result.len() == total).then_some(result)
}

fn ms(time: i64, rate: i64) -> Option<i64> {
    i64::try_from(i128::from(time) * 1000 / i128::from(rate)).ok()
}

fn edit(data: &[u8], samples: &[Cue], movie: i64, media: i64) -> Option<Vec<Cue>> {
    let count = word(data, 4)? as usize;
    let version = data[0];
    if version > 1 || !(1..=32).contains(&count) {
        return None;
    }
    let (mut pos, mut result) = (0i64, Vec::new());
    for i in 0..count {
        let (ticks, start, rate) = if version == 0 {
            let at = 8 + i * 12;
            (
                i64::from(word(data, at)?),
                i64::from(word(data, at + 4)? as i32),
                word(data, at + 8)?,
            )
        } else {
            let at = 8 + i * 20;
            (
                i64::try_from(long(data, at)?).ok()?,
                long(data, at + 8)? as i64,
                word(data, at + 16)?,
            )
        };
        if rate != 65536 || start < -1 || ticks == 0 && count != 1 {
            return None;
        }
        let end = pos.checked_add(ticks)?;
        if start >= 0 {
            let origin = ms(start, media)?;
            let cursor = ms(pos, movie)?;
            let limit = if ticks == 0 {
                i64::MAX
            } else {
                ms(end, movie)?
            };
            for cue in samples {
                if cue.end <= origin {
                    continue;
                }
                let from = cursor.checked_add(cue.start.max(origin) - origin)?;
                if from >= limit {
                    continue;
                }
                let to = cursor.checked_add(cue.end - origin)?.min(limit);
                if from < to {
                    if result.len() >= 50_000 {
                        return None;
                    }
                    result.push(Cue {
                        start: from,
                        end: to,
                    });
                }
            }
        }
        pos = end;
    }
    Some(result)
}

fn parse(data: &[u8], mut sub_id: i64, file_len: u64) -> Option<Vec<Cue>> {
    let moov = children(data)?;
    if get(&moov, b"mvex").is_some() {
        return None;
    }
    let movie = timescale(get(&moov, b"mvhd")?)?;
    for (_, bytes) in moov.iter().filter(|(id, _)| id == b"trak") {
        let trak = children(bytes)?;
        let mdia = children(get(&trak, b"mdia")?)?;
        let handler = get(&mdia, b"hdlr")?.get(8..12)?;
        if !matches!(handler, b"text" | b"sbtl" | b"subt" | b"clcp" | b"subp") {
            continue;
        }
        sub_id -= 1;
        if sub_id != 0 {
            continue;
        }
        let media = timescale(get(&mdia, b"mdhd")?)?;
        let minf = children(get(&mdia, b"minf")?)?;
        let stbl = children(get(&minf, b"stbl")?)?;
        let desc = get(&stbl, b"stsd")?;
        if word(desc, 4)? != 1 {
            return None;
        }
        let codec = header(&desc[8..], (desc.len() - 8) as u64)?.0;
        let empty = match &codec {
            b"tx3g" => 2,
            b"wvtt" => 8,
            _ => return None,
        };
        let sizes = sizes(&stbl)?;
        chunks(&stbl, &sizes, file_len)?;
        let mut starts = runs(get(&stbl, b"stts")?, sizes.len(), false)?;
        let mut duration = 0i64;
        for value in &mut starts {
            let delta = *value;
            *value = duration;
            duration = duration.checked_add(delta)?
        }
        if let Some(data) = get(&stbl, b"ctts") {
            let offsets = runs(data, sizes.len(), true)?;
            for (time, offset) in starts.iter_mut().zip(offsets) {
                *time = time.checked_add(offset)?
            }
        }
        let mut items = Vec::new();
        for (i, &size) in sizes.iter().enumerate() {
            if size <= empty || starts[i] < 0 {
                continue;
            }
            let start = ms(starts[i], media)?;
            let end = ms(starts.get(i + 1).copied().unwrap_or(duration), media)?;
            if end <= start {
                return None;
            }
            items.push(Cue { start, end });
        }
        if let Some(edts) = get(&trak, b"edts") {
            let edits = children(edts)?;
            items = edit(get(&edits, b"elst")?, &items, movie, media)?;
        }
        items.sort_unstable_by_key(|c| c.start);
        items.dedup_by_key(|c| c.start);
        return (!items.is_empty() && items.len() <= 50_000 && items.iter().all(|&c| valid(c)))
            .then_some(items);
    }
    None
}

pub(super) fn extract(file: &mut Reader, sub_id: i64) -> Option<Vec<Cue>> {
    let len = file.len;
    let mut offset = 0;
    for _ in 0..64 {
        let remaining = len.checked_sub(offset)?;
        let (kind, head, size) = header(file.read(offset, remaining.min(16))?, remaining)?;
        if &kind == b"moov" {
            return parse(file.read(offset + head, size - head)?, sub_id, len);
        }
        if !matches!(
            &kind,
            b"ftyp" | b"mdat" | b"free" | b"wide" | b"skip" | b"uuid" | b"pnot" | b"pdin"
        ) {
            return None;
        }
        offset = offset.checked_add(size)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_be_bytes()).collect()
    }
    fn atom(name: &Kind, payload: &[u8]) -> Vec<u8> {
        [
            &(payload.len() as u32 + 8).to_be_bytes()[..],
            &name[..],
            payload,
        ]
        .concat()
    }
    fn movie(kind: &Kind) -> Vec<u8> {
        let scale = words(&[0, 0, 0, 1000]);
        let mut desc = words(&[0, 1]);
        desc.extend(atom(kind, &[]));
        let stbl = atom(
            b"stbl",
            &[
                atom(b"stsd", &desc),
                atom(b"stts", &words(&[0, 1, 4, 1000])),
                atom(b"stsz", &words(&[0, 0, 4, 2, 8, 18, 12])),
                atom(b"stsc", &words(&[0, 1, 1, 2, 1])),
                atom(b"co64", &words(&[0, 2, 0, 128, 0, 138])),
            ]
            .concat(),
        );
        let track = atom(
            b"trak",
            &atom(
                b"mdia",
                &[
                    atom(b"mdhd", &scale),
                    atom(b"hdlr", b"\0\0\0\0\0\0\0\0subt"),
                    atom(b"minf", &stbl),
                ]
                .concat(),
            ),
        );
        [atom(b"mvhd", &scale), track].concat()
    }
    #[test]
    fn gaps_bound_tx3g_and_wvtt_dialogue_and_unknown_formats_decline() {
        let text = movie(b"tx3g");
        let expected = [
            Cue {
                start: 1000,
                end: 2000,
            },
            Cue {
                start: 2000,
                end: 3000,
            },
            Cue {
                start: 3000,
                end: 4000,
            },
        ];
        assert_eq!(parse(&text, 1, 600).unwrap(), expected);
        assert_eq!(parse(&movie(b"wvtt"), 1, 600).unwrap(), expected[1..]);
        assert!(parse(&movie(b"stpp"), 1, 600).is_none());
        assert!(parse(&text, 1, 141).is_none());
        assert!(parse(&text, 2, 600).is_none());
        assert!(parse(&[text.clone(), atom(b"mvex", &[])].concat(), 1, 600).is_none());
        for i in 0..text.len() {
            assert!(parse(&text[..i], 1, 600).is_none())
        }
    }
    #[test]
    fn empty_edit_trim_compact_sizes_and_signed_offsets() {
        let edit_list = words(&[0, 2, 600, u32::MAX, 65536, 1200, 500, 65536]);
        let input = [
            Cue {
                start: 250,
                end: 1500,
            },
            Cue {
                start: 2000,
                end: 3000,
            },
        ];
        assert_eq!(
            edit(&edit_list, &input, 600, 1000).unwrap(),
            [
                Cue {
                    start: 1000,
                    end: 2000
                },
                Cue {
                    start: 2500,
                    end: 3000
                }
            ]
        );
        assert!(edit(&words(&[0, 1, 100, 0, 0]), &input, 1000, 1000).is_none());
        for (n, bytes) in [
            (4, vec![0x12, 0x30]),
            (8, vec![1, 2, 3]),
            (16, vec![0, 1, 0, 2, 0, 3]),
        ] {
            let data = [words(&[0, n, 3]), bytes].concat();
            assert_eq!(sizes(&[(*b"stz2", &data)]).unwrap(), [1, 2, 3]);
        }
        assert_eq!(
            runs(&words(&[0x01000000, 2, 2, 25, 1, (-20i32) as u32]), 3, true).unwrap(),
            [25, 25, -20]
        );
        assert!(header(&[0, 0, 0, 1, b'f', b'r', b'e', b'e'], 8).is_none());
    }
}
