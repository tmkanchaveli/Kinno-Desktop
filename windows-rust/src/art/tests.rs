use super::*;

#[test]
fn cold_grid_caps_all_outstanding_work_and_retries_visible_cards() {
    let (jobs, next) = mpsc::sync_channel(MAX_PENDING);
    let (done, rx) = mpsc::sync_channel(4);
    let mut art = Art {
        entries: HashMap::new(),
        pending: HashSet::new(),
        jobs,
        rx,
        clock: 0,
        total: 0,
    };
    art.prepare("nearby", 1);
    art.prepare("distant", 1);
    art.prepare("tab", 2);
    art.prepare("another-tab", 2);
    assert_eq!(next.try_recv().unwrap(), "card:nearby");
    assert_eq!(next.try_recv().unwrap(), "card:tab");
    assert!(next.try_recv().is_err());

    // Take work off the channel as workers would, leaving the requests
    // outstanding. A channel length check alone cannot enforce this bound.
    for n in 0..6 {
        let key = format!("card:{n}");
        art.load(&key);
        art.load(&key);
        assert_eq!(next.try_recv().unwrap(), key);
    }
    art.load("card:new-grid");
    assert_eq!(art.stats(), (0, 8, 0));
    assert!(next.try_recv().is_err());
    done.send(("card:nearby".into(), None, None)).unwrap();
    art.drain(&Context::default());
    art.prepare("another-tab", 2);
    art.load("card:nearby");
    art.load("card:new-grid");
    assert!(art.card_failed("nearby"));
    assert_eq!(next.try_recv().unwrap(), "card:new-grid");
    assert!(next.try_recv().is_err());
}

#[test]
fn cold_decode_preserves_rgb_and_transparency() {
    use image::{DynamicImage, ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
    use std::io::Cursor;

    let poster = RgbImage::from_fn(360, 540, |x, y| Rgb([x as u8, y as u8, 153]));
    let logo = RgbaImage::from_fn(5, 2, |x, _| Rgba([29, 40, 65, (x * 59) as u8]));
    for (image, format) in [
        (DynamicImage::ImageRgb8(poster), ImageFormat::Jpeg),
        (DynamicImage::ImageRgba8(logo), ImageFormat::Png),
    ] {
        let mut data = Cursor::new(Vec::new());
        image.write_to(&mut data, format).unwrap();
        let bytes = data.into_inner();
        let original = image::load_from_memory(&bytes).unwrap();
        let expected = if original.height() > 512 {
            original.thumbnail(576, 512)
        } else {
            original
        };
        let size = [expected.width() as usize, expected.height() as usize];
        let reference = ColorImage::from_rgba_unmultiplied(size, &expected.to_rgba8());
        let decoded = decode(&bytes, true, false).unwrap();
        assert_eq!(decoded.first().unwrap().size, size);
        assert_eq!(decoded.first().unwrap().pixels, reference.pixels);
    }
}
