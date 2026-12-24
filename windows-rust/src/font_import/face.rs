use super::{INVALID, MAX_BYTES, Result, label};
use std::collections::BTreeSet;
use ttf_parser::{Face, name_id};

/// Standalone sfnt only. Reject collections, compressed web fonts, ambiguous
/// table directories and out-of-bounds or overlapping records before either
/// consumer sees bytes. The per-table checksums also catch truncated copies.
pub(super) fn inspect(data: &[u8]) -> Result<String> {
    if !(12..=MAX_BYTES).contains(&data.len()) {
        return Err(INVALID.into());
    }
    let quadratic = match &data[..4] {
        [0, 1, 0, 0] => true,
        b"OTTO" => false,
        _ => return Err(INVALID.into()),
    };
    let count = u16::from_be_bytes([data[4], data[5]]) as usize;
    let end = 12 + 16 * count;
    if !(1..=256).contains(&count) || end > data.len() {
        return Err(INVALID.into());
    }
    let mut ranges = Vec::with_capacity(count);
    let mut tags = BTreeSet::new();
    for row in data[12..end].chunks_exact(16) {
        let field = |n| u32::from_be_bytes([row[n], row[n + 1], row[n + 2], row[n + 3]]);
        let tag = &row[..4];
        let from = field(8) as usize;
        let len = field(12) as usize;
        if !tags.insert(tag)
            || from < end
            || !from.is_multiple_of(4)
            || from > data.len()
            || len > data.len() - from
        {
            return Err(INVALID.into());
        }
        if len != 0 {
            ranges.push((from, from + len, tag, field(4)));
        }
    }
    ranges.sort_unstable();
    let mut previous = end;
    for (from, to, tag, checksum) in ranges {
        if from < previous {
            return Err(INVALID.into());
        }
        previous = to;
        let mut sum = 0u32;
        for (i, block) in data[from..to].chunks(4).enumerate() {
            if i == 2 && tag == b"head" {
                continue;
            }
            let mut word = [0; 4];
            word[..block.len()].copy_from_slice(block);
            sum = sum.wrapping_add(u32::from_be_bytes(word));
        }
        if sum != checksum {
            return Err(INVALID.into());
        }
    }

    let face = Face::parse(data, 0).map_err(|_| INVALID)?;
    let t = face.tables();
    if face.number_of_glyphs() < 2
        || face.ascender() <= face.descender()
        || t.hmtx.is_none()
        || if quadratic {
            t.glyf.is_none()
        } else {
            t.cff.is_none() && t.cff2.is_none()
        }
        || !t
            .cmap
            .is_some_and(|c| c.subtables.into_iter().any(|tab| tab.is_unicode()))
        || face.names().len() > 2048
    {
        return Err(INVALID.into());
    }

    // Prefer typographic family and Windows English, then other Unicode names
    // from that family. Never send a filename or untrusted path to the player.
    let mut best = None;
    for name in face.names() {
        if !matches!(name.name_id, name_id::TYPOGRAPHIC_FAMILY | name_id::FAMILY)
            || name.name.len() > 320
        {
            continue;
        }
        let rank = (name.name_id == name_id::FAMILY, name.language_id != 0x409);
        if best.as_ref().is_some_and(|(old, _)| *old <= rank) {
            continue;
        }
        if let Some(family) = name
            .to_string()
            .filter(|s| label(s) && !s.contains(['\\', '/', ':']))
        {
            best = Some((rank, family.trim().to_owned()));
        }
    }
    best.map(|(_, name)| name).ok_or_else(|| INVALID.into())
}
