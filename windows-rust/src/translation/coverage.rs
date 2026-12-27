pub(super) const MAX_UTF16: usize = 4096;
pub(super) const MAX_PIXELS: usize = 4 * 1024 * 1024;
pub(super) const MAX_HEIGHT: u32 = 4096;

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
        (cfg!(target_os = "macos")
            && matches!(c as u32, 0x10a0..=0x10ff | 0x1c90..=0x1cbf | 0x2d00..=0x2d2f))
            || matches!(c as u32,
        0x0300..=0x036f | 0x0590..=0x109f | 0x1100..=0x11ff |
        0x1780..=0x18af | 0x200c..=0x200f | 0x202a..=0x202e | 0x2066..=0x2069 |
        0x2e80..=0x312f | 0x3130..=0x318f | 0x31a0..=0x31ff |
        0x3400..=0x9fff | 0xa960..=0xa97f | 0xac00..=0xd7ff | 0xf900..=0xfaff |
        0xfb1d..=0xfdff | 0xfe70..=0xfefc | 0xff01..=0xffef |
        0x1b000..=0x1b16f | 0x1ee00..=0x1eeff | 0x20000..=0x323af)
    })
}
