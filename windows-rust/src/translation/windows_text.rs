//! CPU-only text shaping using local Windows fonts. No cache or OS window.
//! A failed draw, unsupported glyph, empty ink or unsafe request returns None.
mod draw;
use windows::{
    Win32::Graphics::DirectWrite::*,
    core::{Interface, PCWSTR, w},
};
use windows_sys::Win32::Globalization::{
    C2_LEFTTORIGHT, C2_RIGHTTOLEFT, CT_CTYPE2, GetStringTypeW,
};

const MAX_UTF16: usize = 4096;
const MAX_PIXELS: usize = 4 * 1024 * 1024;
const MAX_HEIGHT: u32 = 4096;

/// A top-to-bottom, tightly cropped 8-bit coverage image. No row padding.
#[derive(Clone, PartialEq, Eq)]
pub struct Mask {
    pub width: u32,
    pub height: u32,
    pub alpha: Vec<u8>,
    pub rtl: bool,
    pub clipped: bool,
}

/// Select complex scripts, bidi controls and ideographs absent from Inter.
/// Ordinary Latin, Cyrillic and Greek labels keep the normal egui path.
pub fn needs_shaping(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c as u32,
        0x0300..=0x036f | 0x0590..=0x109f | 0x1100..=0x11ff |
        0x1780..=0x18af | 0x200c..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069 |
        0x2e80..=0x312f | 0x3130..=0x318f | 0x31a0..=0x31ff |
        0x3400..=0x9fff | 0xa960..=0xa97f | 0xac00..=0xd7ff | 0xf900..=0xfaff |
        0xfb1d..=0xfdff | 0xfe70..=0xfefc | 0xff01..=0xffef |
        0x1b000..=0x1b16f | 0x1ee00..=0x1eeff | 0x20000..=0x323af)
    })
}

fn direction(text: &[u16]) -> Option<bool> {
    let mut classes = vec![0u16; text.len()];
    // SAFETY: explicit bounded length, one writable class per UTF-16 unit.
    if unsafe {
        GetStringTypeW(
            CT_CTYPE2,
            text.as_ptr(),
            text.len() as i32,
            classes.as_mut_ptr(),
        )
    } == 0
    {
        return None;
    }
    // Neutral punctuation and weak numbers do not choose a paragraph direction.
    Some(
        classes
            .into_iter()
            .find_map(|v| match v as u32 {
                C2_LEFTTORIGHT => Some(false),
                C2_RIGHTTOLEFT => Some(true),
                _ => None,
            })
            .unwrap_or(false),
    )
}

fn font(text: &[u16]) -> (PCWSTR, PCWSTR) {
    for &c in text {
        match c {
            0x0590..=0x05ff => return (w!("Segoe UI"), w!("he-IL")),
            0x0600..=0x08ff | 0xfb50..=0xfdff | 0xfe70..=0xfefc => {
                let urdu = text.iter().any(|v| {
                    matches!(
                        *v,
                        0x0679
                            | 0x067e
                            | 0x0686
                            | 0x0688
                            | 0x0691
                            | 0x06a9
                            | 0x06af
                            | 0x06ba
                            | 0x06be
                            | 0x06c1
                            | 0x06cc
                            | 0x06d2
                    )
                });
                return (w!("Segoe UI"), if urdu { w!("ur-PK") } else { w!("ar-SA") });
            }
            0x0980..=0x09ff => return (w!("Nirmala UI"), w!("bn-BD")),
            0x0b80..=0x0bff => return (w!("Nirmala UI"), w!("ta-IN")),
            0x3040..=0x30ff | 0x3400..=0x9fff | 0xff61..=0xff9f => {
                return (w!("Yu Gothic UI"), w!("ja-JP"));
            }
            _ => {}
        }
    }
    (w!("Segoe UI"), w!("en-US"))
}

struct Layout {
    inner: IDWriteTextLayout,
    metrics: DWRITE_TEXT_METRICS,
}

impl Layout {
    fn new(
        factory: &IDWriteFactory2,
        format: &IDWriteTextFormat,
        text: &[u16],
        width: u32,
    ) -> Option<Self> {
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: DirectWrite copies the UTF-16 slice. The format and output
        // remain alive through both calls. The full height is measured first.
        let inner = unsafe {
            let layout = factory
                .CreateTextLayout(text, format, width as f32, MAX_HEIGHT as f32)
                .ok()?;
            layout.GetMetrics(&mut metrics).ok()?;
            layout
        };
        if ![metrics.width, metrics.height, metrics.left, metrics.top]
            .iter()
            .all(|v| v.is_finite())
            || metrics.height <= 0.
            || metrics.lineCount == 0
        {
            return None;
        }
        Some(Self { inner, metrics })
    }
    fn fits(&self, width: u32, lines: usize, pad: u32) -> bool {
        self.metrics.lineCount as usize <= lines
            && self.metrics.height.ceil() <= (MAX_HEIGHT - 2 * pad) as f32
            && self.metrics.width <= width as f32 + 0.01
            && (self.metrics.width.ceil() as usize + 2 * pad as usize)
                * (self.metrics.height.ceil() as usize + 2 * pad as usize)
                <= MAX_PIXELS
    }
    fn breaks(&self, text: &[u16], lines: usize) -> Option<Vec<usize>> {
        let mut rows = vec![DWRITE_LINE_METRICS::default(); text.len() + 1];
        let mut clusters = vec![DWRITE_CLUSTER_METRICS::default(); text.len()];
        let (mut nr, mut nc) = (0, 0);
        // SAFETY: the writable metric slices cover every UTF-16 unit and a
        // possible final empty row. Their actual counts are checked below.
        unsafe {
            self.inner.GetLineMetrics(Some(&mut rows), &mut nr).ok()?;
            self.inner
                .GetClusterMetrics(Some(&mut clusters), &mut nc)
                .ok()?;
        }
        let limit: usize = rows
            .get(..nr as usize)?
            .iter()
            .take(lines)
            .map(|r| r.length as usize)
            .sum();
        let mut cuts = vec![0usize];
        let mut offset = 0usize;
        for cluster in clusters.get(..nc as usize)? {
            offset = offset.checked_add(cluster.length as usize)?;
            // Drop at least one cluster at the input cap. It may be an
            // incomplete combining sequence. Never split a surrogate pair.
            if offset >= text.len() || offset > limit {
                break;
            }
            if !(0xdc00..=0xdfff).contains(&text[offset]) {
                cuts.push(offset)
            }
        }
        Some(cuts)
    }
}

/// Weight is in the Windows 1..=999 range. The caller supplies physical
/// pixels, with a finite 1..=256 px em, a 1..=8192 px width and 1..=128 lines.
/// Long input is bounded before shaping. Ellipsis fitting uses only native
/// cluster boundaries, preserving the logical end of RTL and mixed labels.
pub fn rasterize(
    text: &str,
    weight: u16,
    px: f32,
    max_width: u32,
    max_lines: usize,
) -> Option<Mask> {
    if !(1.0..=256.0).contains(&px)
        || !(1..=8192).contains(&max_width)
        || !(1..=128).contains(&max_lines)
    {
        return None;
    }
    let mut units = Vec::with_capacity(text.len().min(MAX_UTF16));
    let mut limited = false;
    let mut has_content = false;
    for c in text.chars() {
        if units.len() + c.len_utf16() > MAX_UTF16 {
            limited = true;
            break;
        }
        let c = if c.is_control() && !matches!(c, '\n' | '\r' | '\t') {
            ' '
        } else {
            c
        };
        has_content |= !c.is_whitespace()
            && !matches!(c as u32,
            0x061c | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2069 | 0xfeff);
        units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
    }
    // Otherwise an empty multi-line label can turn into a visible ellipsis.
    if !has_content {
        return None;
    }
    let rtl = direction(&units)?;
    let (family, locale) = font(&units);
    // SAFETY: factory, format and fallback are ref-counted Windows interfaces.
    // All names are static NUL-terminated UTF-16. No download queue is used.
    let (factory, format) = unsafe {
        let factory: IDWriteFactory2 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let format = factory
            .CreateTextFormat(
                family,
                None,
                DWRITE_FONT_WEIGHT(weight.clamp(1, 999) as i32),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px,
                locale,
            )
            .ok()?;
        let extended: IDWriteTextFormat1 = format.cast().ok()?;
        extended
            .SetFontFallback(&factory.GetSystemFontFallback().ok()?)
            .ok()?;
        format
            .SetReadingDirection(if rtl {
                DWRITE_READING_DIRECTION_RIGHT_TO_LEFT
            } else {
                DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
            })
            .ok()?;
        format
            .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)
            .ok()?;
        format
            .SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)
            .ok()?;
        (factory, format)
    };
    let pad = px.ceil() as u32 + 2;
    let original = Layout::new(&factory, &format, &units, max_width)?;
    let clipped = limited || !original.fits(max_width, max_lines, pad);
    let layout = if clipped {
        // A binary search bounds the number of additional shaping passes.
        let cuts = original.breaks(&units, max_lines)?;
        let (mut low, mut high, mut best) = (0usize, cuts.len(), None);
        let mut sample = Vec::with_capacity(units.len() + 1);
        while low < high {
            let at = (low + high) / 2;
            sample.clear();
            sample.extend_from_slice(&units[..cuts[at]]);
            while sample
                .last()
                .is_some_and(|&c| char::from_u32(c as u32).is_some_and(char::is_whitespace))
            {
                sample.pop();
            }
            sample.push(0x2026);
            let trial = Layout::new(&factory, &format, &sample, max_width)?;
            if trial.fits(max_width, max_lines, pad) {
                best = Some(trial);
                low = at + 1
            } else {
                high = at
            }
        }
        best?
    } else {
        original
    };
    draw::render(factory, layout, max_width, pad, rtl, clipped)
}
