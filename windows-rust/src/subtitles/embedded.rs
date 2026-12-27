//! Read only the container index, track descriptions and timing tables.
//! Never demux audio/video or seek the playing instance. Incomplete indexes,
//! transformed timestamps and unsupported containers provide no text reference.
use super::{Cue, ranges::Reader, valid};
use std::{collections::BTreeMap, path::Path, sync::atomic::AtomicBool};

const SEGMENT: u64 = 0x18538067;
const SEEK_HEAD: u64 = 0x114d9b74;
const INFO: u64 = 0x1549a966;
const TRACKS: u64 = 0x1654ae6b;
const CUES: u64 = 0x1c53bb6b;

fn uint(data: &[u8]) -> Option<u64> {
    if !(1..=8).contains(&data.len()) {
        return None;
    }
    Some(data.iter().fold(0, |a, &b| (a << 8) | u64::from(b)))
}

fn vint(data: &mut &[u8], id: bool) -> Option<u64> {
    let width = data.first()?.leading_zeros() as usize + 1;
    if width > if id { 4 } else { 8 } {
        return None;
    }
    let bits = uint(data.get(..width)?)?;
    *data = &data[width..];
    if id {
        return Some(bits);
    }
    let mask = (1_u64 << (width * 7)) - 1;
    // Unknown-size blocks are valid for live streams but not usable here.
    ((bits & mask) != mask).then_some(bits & mask)
}

fn next<'a>(data: &mut &'a [u8]) -> Option<(u64, &'a [u8])> {
    let id = vint(data, true)?;
    let len = usize::try_from(vint(data, false)?).ok()?;
    let (payload, rest) = data.split_at_checked(len)?;
    *data = rest;
    Some((id, payload))
}

fn field(mut data: &[u8], key: u64) -> Option<&[u8]> {
    while !data.is_empty() {
        let (id, payload) = next(&mut data)?;
        if id == key {
            return Some(payload);
        }
    }
    None
}

fn header(file: &mut Reader, offset: u64, limit: u64) -> Option<(u64, u64, u64)> {
    let n = limit.checked_sub(offset)?.min(12) as usize;
    let mut data = file.read(offset, n as u64)?;
    let id = vint(&mut data, true)?;
    let len = vint(&mut data, false)?;
    let start = offset + (n - data.len()) as u64;
    let end = start.checked_add(len)?;
    (end <= limit).then_some((id, start, end))
}

fn read(file: &mut Reader, start: u64, end: u64, cap: u64) -> Option<Vec<u8>> {
    let len = end.checked_sub(start)?;
    if len > cap {
        return None;
    }
    Some(file.read(start, len)?.to_vec())
}

fn locate(file: &mut Reader, base: u64, end: u64) -> Option<BTreeMap<u64, u64>> {
    let mut locations = BTreeMap::new();
    let mut offset = base;
    let mut hops = 0;
    for _ in 0..32 {
        let (key, from, to) = header(file, offset, end)?;
        let mut following = to;
        if key == SEEK_HEAD {
            hops += 1;
            if hops > 4 || to - from > 2 * 1024 * 1024 {
                return None;
            }
            let mut head = file.read(from, to - from)?;
            while !head.is_empty() {
                let (id, entry) = next(&mut head)?;
                if id != 0x4dbb {
                    continue;
                }
                let kind = uint(field(entry, 0x53ab)?)?;
                let pos = base.checked_add(uint(field(entry, 0x53ac)?)?)?;
                if pos >= end {
                    return None;
                }
                if matches!(kind, INFO | TRACKS | CUES) {
                    locations.entry(kind).or_insert(pos);
                }
                if kind == SEEK_HEAD && pos > offset {
                    following = pos;
                }
            }
        } else if matches!(key, INFO | TRACKS | CUES) {
            locations.insert(key, offset);
        } else if key == 0x1f43b675 {
            // No trustworthy location. Do not search arbitrary video bytes
            // for byte patterns resembling an index.
            return None;
        }
        if locations.len() == 3 {
            return Some(locations);
        }
        offset = following;
    }
    None
}

fn track(mut list: &[u8], mut ordinal: i64) -> Option<u64> {
    while !list.is_empty() {
        let (key, entry) = next(&mut list)?;
        if key != 0xae || uint(field(entry, 0x83)?)? != 17 {
            continue;
        }
        ordinal -= 1;
        if ordinal != 0 {
            continue;
        }
        if !matches!(
            field(entry, 0x86)?,
            b"S_TEXT/UTF8"
                | b"S_TEXT/ASS"
                | b"S_TEXT/SSA"
                | b"S_TEXT/WEBVTT"
                | b"D_WEBVTT/SUBTITLES"
                | b"D_WEBVTT/CAPTIONS"
        ) {
            return None;
        }
        // TrackTimestampScale, TrackOffset and CodecDelay change the time base.
        if [0x23314f, 0x537f, 0x56aa]
            .iter()
            .any(|k| field(entry, *k).is_some())
        {
            return None;
        }
        return uint(field(entry, 0xd7)?).filter(|&n| n != 0);
    }
    None
}

fn indexed(mut list: &[u8], number: u64, scale: u64) -> Option<Vec<Cue>> {
    if scale == 0 {
        return None;
    }
    let ms = |ticks: u64| {
        i64::try_from(ticks.checked_mul(scale)?.checked_add(500_000)? / 1_000_000).ok()
    };
    let mut out = Vec::new();
    while !list.is_empty() {
        let (key, mut point) = next(&mut list)?;
        if key != 0xbb {
            continue;
        }
        let time = uint(field(point, 0xb3)?)?;
        while !point.is_empty() {
            let (id, position) = next(&mut point)?;
            if id != 0xb7 || uint(field(position, 0xf7)?)? != number {
                continue;
            }
            let stop = match field(position, 0xb2) {
                Some(raw) => ms(time.checked_add(uint(raw)?)?)?,
                None => -1,
            };
            let cue = Cue {
                start: ms(time)?,
                end: stop,
            };
            if cue.start >= 36_000_000_000 || out.len() >= 50_000 {
                return None;
            }
            out.push(cue);
        }
    }
    out.sort_unstable_by_key(|c| c.start);
    out.dedup_by_key(|c| c.start);
    for i in 0..out.len() {
        if out[i].end < 0 {
            // Match the desktop fallback for text indexes that store only
            // starts. Alignment compares starts exclusively.
            let start = out[i].start;
            out[i].end = out
                .get(i + 1)
                .map_or(start + 2000, |next| next.start.min(start + 4000));
        }
        if !valid(out[i]) {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// Read one already-selected local file. A libmpv embedded subtitle ID is
/// one-based and includes bitmap subtitle tracks in its ordinal count.
pub fn embedded(path: &Path, sub_id: i64) -> Option<Vec<Cue>> {
    let alive = AtomicBool::new(true);
    let mut file = Reader::local(path, &alive)?;
    extract(&mut file, sub_id)
}

pub(super) fn extract(file: &mut Reader, sub_id: i64) -> Option<Vec<Cue>> {
    if !(1..=512).contains(&sub_id) {
        return None;
    }
    if file.read(0, 4)? != [0x1a, 0x45, 0xdf, 0xa3] {
        return super::mp4::extract(file, sub_id);
    }
    let (0x1a45dfa3, _, start) = header(file, 0, file.len)? else {
        return None;
    };
    let (SEGMENT, base, end) = header(file, start, file.len)? else {
        return None;
    };
    let locations = locate(file, base, end)?;
    let mut get = |key, cap| {
        let (id, from, to) = header(file, *locations.get(&key)?, end)?;
        if id != key {
            return None;
        }
        read(file, from, to, cap)
    };
    let info = get(INFO, 512 * 1024)?;
    let scale = match field(&info, 0x2ad7b1) {
        Some(size) => uint(size)?,
        None => 1_000_000,
    };
    let tracks = get(TRACKS, 4 * 1024 * 1024)?;
    let number = track(&tracks, sub_id)?;
    let cues = get(CUES, 8 * 1024 * 1024)?;
    indexed(&cues, number, scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seek_bounds_bad_sizes_and_timestamps() {
        for bad in [
            &[][..],
            &[0, 1, 2],
            &[0xbb, 0xff],
            &[0xbb, 0x8f, 0x01],
            &[0xbb, 0x81, 0xff],
        ] {
            assert!(indexed(bad, 1, 1_000_000).is_none());
        }
        let point = [
            0xbb, 0x8b, 0xb3, 0x81, 2, 0xb7, 0x86, 0xf7, 0x81, 3, 0xb2, 0x81, 4,
        ];
        assert_eq!(
            indexed(&point, 3, 2_000_000).unwrap(),
            [Cue { start: 4, end: 12 }]
        );
        assert!(indexed(&point, 1, 1_000_000).is_none());
        assert!(indexed(&point, 3, u64::MAX).is_none());
        assert!(indexed(&point, 3, 0).is_none());
        let untimed = [0xbb, 0x88, 0xb3, 0x81, 2, 0xb7, 0x83, 0xf7, 0x81, 3];
        assert_eq!(
            indexed(&untimed, 3, 1_000_000).unwrap(),
            [Cue {
                start: 2,
                end: 2002
            }]
        );
    }
    #[test]
    fn bitmap_counts_but_is_not_a_text_reference() {
        let mut list = vec![
            0xae, 0x8c, 0x83, 0x81, 17, 0xd7, 0x81, 2, 0x86, 0x84, b'P', b'G', b'S', b'0',
        ];
        list.extend([0xae, 0x93, 0x83, 0x81, 17, 0xd7, 0x81, 7, 0x86, 0x8b]);
        list.extend(b"S_TEXT/UTF8");
        assert_eq!(track(&list, 1), None);
        assert_eq!(track(&list, 2), Some(7));
        assert_eq!(track(&list, 3), None);
    }
}
