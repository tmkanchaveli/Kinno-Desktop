//! Decode animated provider artwork off the UI thread. A long, large or invalid
//! animation takes the ordinary still-image path. Never loop a partial clip.
use eframe::egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use image::{AnimationDecoder, ImageDecoder, ImageFormat, metadata::LoopCount};
use std::{io::Cursor, time::Duration};

#[derive(Default)]
pub(super) struct Frames<T> {
    // End of each frame in milliseconds, measured from the start of a loop.
    images: Vec<(T, u64)>,
    plays: Option<u32>,
}

impl<T> Frames<T> {
    pub fn first(&self) -> Option<&T> {
        self.images.first().map(|(image, _)| image)
    }

    pub fn at(&self, elapsed: Duration) -> Option<(&T, Option<Duration>)> {
        if self.images.len() < 2 {
            return None;
        }
        let (last, duration) = self.images.last()?;
        let ms = elapsed.as_millis() as u64;
        if self.plays.is_some_and(|n| ms / duration >= u64::from(n)) {
            return Some((last, None));
        }
        let time = ms % duration;
        let index = self.images.partition_point(|(_, end)| *end <= time);
        let (image, end) = &self.images[index];
        Some((image, Some(Duration::from_millis(end - time))))
    }
}

impl Frames<ColorImage> {
    pub fn still(image: ColorImage) -> Self {
        Self {
            images: vec![(image, 0)],
            plays: None,
        }
    }

    pub fn bytes(&self) -> usize {
        self.images.iter().map(|(i, _)| i.pixels.len() * 4).sum()
    }

    pub fn upload(self, ctx: &Context) -> Frames<TextureHandle> {
        Frames {
            images: self
                .images
                .into_iter()
                .map(|(image, end)| {
                    (
                        ctx.load_texture("artwork", image, TextureOptions::LINEAR),
                        end,
                    )
                })
                .collect(),
            plays: self.plays,
        }
    }
}

pub(super) fn animation(bytes: &[u8], format: Option<ImageFormat>) -> Option<Frames<ColorImage>> {
    // Check the container before constructing an extra decoder for ordinary
    // posters. The actual decoder validates the header and frame boundaries.
    let reader = Cursor::new(bytes);
    match format? {
        ImageFormat::Gif => {
            let mut decoder = image::codecs::gif::GifDecoder::new(reader).ok()?;
            if !fits(decoder.dimensions()) {
                return None;
            }
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(32 * 1024 * 1024);
            decoder.set_limits(limits).ok()?;
            collect(decoder)
        }
        ImageFormat::WebP if bytes.get(12..16) == Some(b"VP8X") && bytes.get(20)? & 2 != 0 => {
            let decoder = image::codecs::webp::WebPDecoder::new(reader).ok()?;
            if !decoder.has_animation() || !fits(decoder.dimensions()) {
                return None;
            }
            collect(decoder)
        }
        ImageFormat::Png
            if bytes[..bytes.len().min(65536)]
                .windows(4)
                .any(|w| w == b"acTL") =>
        {
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(32 * 1024 * 1024);
            let decoder = image::codecs::png::PngDecoder::with_limits(reader, limits).ok()?;
            if !decoder.is_apng().ok()? || !fits(decoder.dimensions()) {
                return None;
            }
            collect(decoder.apng().ok()?)
        }
        _ => None,
    }
}

fn fits((width, height): (u32, u32)) -> bool {
    width <= 2048 && height <= 2048 && width * height <= 1_048_576
}

fn collect<'a>(decoder: impl AnimationDecoder<'a>) -> Option<Frames<ColorImage>> {
    let plays = match decoder.loop_count() {
        LoopCount::Finite(n) => Some(n.get()),
        LoopCount::Infinite => None,
    };
    let mut images = Vec::new();
    let mut end = 0;
    let mut bytes_left = 4 * 1024 * 1024_usize;
    for frame in decoder.into_frames() {
        if images.len() == 48 {
            return None;
        }
        let frame = frame.ok()?;
        let (num, den) = frame.delay().numer_denom_ms();
        end += u64::from(num.checked_div(den)?.max(40));
        let pixels = frame.into_buffer();
        let pixels = if pixels.width() > 320 || pixels.height() > 360 {
            image::DynamicImage::ImageRgba8(pixels)
                .thumbnail(320, 360)
                .into_rgba8()
        } else {
            pixels
        };
        bytes_left = bytes_left.checked_sub(pixels.len())?;
        let size = [pixels.width() as usize, pixels.height() as usize];
        images.push((ColorImage::from_rgba_unmultiplied(size, &pixels), end));
    }
    (images.len() > 1).then_some(Frames { images, plays })
}

/// Mean of the most populous RGB bucket. Ignore transparent logo padding.
// A coarse colour field from the already-decoded banner. Never fetch the
// same image again or blur a window-sized texture on the UI thread.
pub(super) fn ambient(im: &ColorImage) -> Option<ColorImage> {
    let [w, h] = im.size;
    if w < 360 || h < 180 || w <= h { return None }
    let mut pixels = Vec::with_capacity(96);
    for y in 0..8 {
        for x in 0..12 {
            let mut sums = [0_u32; 3];
            for j in 0..4 {
                for i in 0..4 {
                    let sx = (8*x+2*i+1)*w/96;
                    let sy = (8*y+2*j+1)*h/64;
                    let col = im.pixels[sy*w+sx];
                    for (sum,c) in sums.iter_mut().zip(col.to_array()) {
                        *sum += u32::from(c);
                    }
                }
            }
            let [r,g,b] = sums.map(|sum| (sum/16) as u8);
            pixels.push(Color32::from_rgb(r,g,b));
        }
    }
    Some(ColorImage::new([12,8],pixels))
}

pub(super) fn dominant(image: &ColorImage) -> Option<Color32> {
    let mut bins = [[0_u32; 4]; 64];
    for color in image
        .pixels
        .iter()
        .step_by(image.pixels.len().div_ceil(2048).max(1))
    {
        if color.a() < 192 {
            continue;
        }
        let [r, g, b, _] = color.to_srgba_unmultiplied();
        let bin = (r >> 6) * 16 + (g >> 6) * 4 + (b >> 6);
        let bucket = &mut bins[bin as usize];
        bucket[0] += 1;
        bucket[1] += u32::from(r);
        bucket[2] += u32::from(g);
        bucket[3] += u32::from(b);
    }
    let [n, r, g, b] = bins.into_iter().max_by_key(|b| b[0])?;
    (n > 0).then(|| Color32::from_rgb((r / n) as u8, (g / n) as u8, (b / n) as u8))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_boundaries_and_final_hold() {
        let looped = Frames {
            images: vec![(1, 100), (2, 350)],
            plays: Some(2),
        };
        let at = |ms| looped.at(Duration::from_millis(ms)).unwrap();
        assert_eq!(at(99), (&1, Some(Duration::from_millis(1))));
        assert_eq!(at(100), (&2, Some(Duration::from_millis(250))));
        assert_eq!(at(350).0, &1);
        assert_eq!(at(700), (&2, None));
    }
    #[test]
    fn dominant_ignores_transparency() {
        let image = ColorImage::new(
            [2, 2],
            vec![
                Color32::RED,
                Color32::TRANSPARENT,
                Color32::GREEN,
                Color32::RED,
            ],
        );
        assert_eq!(dominant(&image), Some(Color32::RED));
    }
}
