use kinno_windows::translation::native_text::{Mask, needs_shaping, rasterize};

const SAMPLES: [(&str, &str, &str, bool); 6] = [
    (
        "ar",
        "الصفحة الرئيسية",
        "إعدادات تشغيل الفيديو، الترجمة والصوت",
        true,
    ),
    ("he", "הגדרות", "הגדרות הפעלה, כתוביות ושמע", true),
    ("ur", "ترتیبات", "ویڈیو، آواز اور سب ٹائٹل کی ترتیبات", true),
    ("bn", "সাবটাইটেল", "ভিডিও, অডিও এবং সাবটাইটেল সেটিংস", false),
    ("ta", "வசனங்கள்", "காணொளி, ஒலி மற்றும் வசன அமைப்புகள்", false),
    ("ja", "字幕の設定", "動画の再生、字幕と音声の設定", false),
];

fn mask(s: &str, weight: u16, px: f32, width: u32, lines: usize) -> Mask {
    let m = rasterize(s, weight, px, width, lines).unwrap_or_else(|| {
        let sample: String = s.chars().take(24).collect();
        panic!("Native shaping failed for {sample:?} at {px}px, width {width}, {lines} lines")
    });
    assert!((1..=width).contains(&m.width) && (1..=4096).contains(&m.height));
    assert_eq!(m.alpha.len(), m.width as usize * m.height as usize);
    assert!(m.alpha.len() <= 4 * 1024 * 1024);
    let row = m.width as usize;
    assert!(m.alpha[..row].iter().any(|&a| a > 0));
    assert!(m.alpha[m.alpha.len() - row..].iter().any(|&a| a > 0));
    assert!(m.alpha.chunks_exact(row).any(|a| a[0] > 0));
    assert!(m.alpha.chunks_exact(row).any(|a| a[row - 1] > 0));
    assert!(m.alpha.iter().any(|a| *a > 0 && *a < 255));
    m
}

#[test]
fn six_locales_have_distinct_nonempty_ink_and_native_wrapping() {
    let mut unique = Vec::new();
    for (lang, short, long, rtl) in SAMPLES {
        assert!(needs_shaping(short));
        let a = mask(short, 600, 28., 380, 1);
        assert_eq!(a.rtl, rtl, "{lang}");
        assert!(!a.clipped, "{lang}");
        let b = mask(long, 400, 24., 170, 8);
        let c = mask(long, 400, 24., 170, 1);
        assert_eq!((b.rtl, c.rtl), (rtl, rtl));
        assert!(!b.clipped && c.clipped && b.height > c.height, "{lang}");
        assert_ne!(b.alpha, c.alpha);
        assert!(!unique.contains(&a.alpha));
        unique.push(a.alpha);
    }
}

#[test]
fn weak_leading_numbers_and_punctuation_do_not_select_direction() {
    for (s, rtl) in [
        ("2026 · (עברית)", true),
        ("12:05 — العربية", true),
        ("۱۲ · اردو", true),
        ("123 かな", false),
        ("EN — עברית", false),
        ("১০:৫৫ — বাংলা", false),
    ] {
        assert_eq!(mask(s, 400, 22., 640, 1).rtl, rtl);
    }
    let mixed = mask("字幕 · עברית · தமிழ் · বাংলা · اردو", 500, 24., 660, 2);
    assert!(!mixed.clipped);
    for s in ["", "Settings", "Кино", "Français", "Ελληνικά", "2 / 5"] {
        assert!(!needs_shaping(s))
    }
    for s in ["Q\u{0301}", "a\u{200d}b", "ｶﾀｶﾅ", "\u{20000}"] {
        assert!(needs_shaping(s))
    }
}

#[test]
fn deliberate_line_breaks_stay_ordered_in_both_directions() {
    for (a, b) in [("日", "日本語の字幕"), ("א", "הגדרות הפעלה")] {
        let short = mask(a, 400, 26., 500, 1);
        let long = mask(b, 400, 26., 500, 1);
        assert!(long.width > short.width * 3);
        for (pair, first_short) in [(format!("{a}\r\n{b}"), true), (format!("{b}\n{a}"), false)] {
            let both = mask(&pair, 400, 26., 500, 2);
            assert!(!both.clipped);
            let rows = both
                .alpha
                .chunks_exact(both.width as usize)
                .map(|r| r.iter().filter(|&&a| a > 0).count())
                .collect::<Vec<_>>();
            let top = rows[..rows.len() / 2].iter().sum::<usize>();
            let bottom = rows[rows.len() / 2..].iter().sum::<usize>();
            assert_eq!(top < bottom, first_short);
            assert!(mask(&pair, 400, 26., 500, 1).clipped);
        }
    }
}

#[test]
fn clipped_text_uses_native_clusters_and_an_ellipsis() {
    for (_, short, _, _) in SAMPLES {
        let input = format!("{short}\n{short}");
        let clipped = mask(&input, 500, 22., 440, 1);
        let expected = mask(&format!("{short}…"), 500, 22., 440, 1);
        assert!(clipped.clipped);
        assert_eq!(clipped.alpha, expected.alpha);
    }
    for token in ["عَرَبِيّ", "கி", "ক্ষ", "שָׁלוֹם", "か\u{3099}"] {
        let m = mask(&token.repeat(6000), 600, 21., 190, 2);
        assert!(m.clipped);
    }
}

#[test]
fn bad_dimensions_and_unsupported_glyphs_do_not_create_textures() {
    for v in [0., -4., f32::INFINITY, f32::NAN, 257., f32::MAX] {
        assert!(rasterize("読", 400, v, 300, 1).is_none());
    }
    for (w, h) in [(0, 1), (50, 0), (8193, 1), (1, 129), (u32::MAX, usize::MAX)] {
        assert!(rasterize("读", 400, 19., w, h).is_none());
    }
    let invalid = ["", "   ", "\r\n \0", "\u{10ffff}", "\u{0378}"];
    let unexpected = invalid
        .iter()
        .enumerate()
        .filter_map(|(n, s)| {
            rasterize(s, 400, 20., 200, 1).map(|m| (n, m.width, m.height, m.clipped))
        })
        .collect::<Vec<_>>();
    assert!(unexpected.is_empty(), "{unexpected:?}");
    let big = mask("景", 999, 256., 8192, 128);
    assert!(!big.clipped);
    assert!(rasterize("日本語", 400, 28., 1, 1).is_none());
}

#[cfg(target_os = "macos")]
#[test]
fn core_text_ignores_noncharacters_in_all_unicode_planes() {
    let endings = (0..=16).flat_map(|plane| [0xfffe, 0xffff].map(|low| (plane << 16) | low));
    for code in (0xfdd0..=0xfdef).chain(endings) {
        let label = char::from_u32(code).unwrap().to_string();
        assert!(rasterize(&label, 400, 20., 200, 1).is_none(), "U+{code:04X}");
    }
    assert!(rasterize("字幕", 400, 20., 200, 1).is_some());
}

#[test]
fn repeated_and_concurrent_masks_do_not_cross_contaminate() {
    let text = "日本語 17 · العربية · হোম";
    let first = mask(text, 400, 19., 450, 1);
    let bold = mask(text, 700, 19., 450, 1);
    assert_ne!(first.alpha, bold.alpha);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                for _ in 0..24 {
                    assert!(mask(text, 400, 19., 450, 1) == first);
                    assert!(mask(text, 700, 19., 450, 1) == bold);
                }
            });
        }
    });
}

#[test]
#[ignore = "explicit synthetic report in a fresh release-text evidence directory"]
fn write_contact_sheet() {
    use std::{fs::File, path::PathBuf};
    let out = PathBuf::from(std::env::var_os("KINNO_TEXT_EVIDENCE").unwrap());
    assert!(
        out.is_absolute()
            && out
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("release-text-")
    );
    std::fs::create_dir(&out).unwrap();
    let mut page = image::GrayImage::new(1200, 6 * 188);
    let mut evidence = Vec::new();
    for (i, (lang, short, long, rtl)) in SAMPLES.into_iter().enumerate() {
        let mixed = format!("2026 · {short} (12:05)");
        for (col, (value, weight, size, width, lines)) in [
            (short, 600, 29., 270, 1),
            (&*mixed, 400, 23., 340, 1),
            (long, 400, 24., 246, 5),
            (long, 400, 24., 190, 1),
        ]
        .into_iter()
        .enumerate()
        {
            let m = mask(value, weight, size, width, lines);
            assert_eq!(m.rtl, rtl);
            assert_eq!(m.clipped, col == 3);
            assert!(m.height <= 182);
            let start = [14, 307, 674, 957][col];
            let x = start + if m.rtl { width - m.width } else { 0 };
            let y = i as u32 * 188 + (188 - m.height) / 2;
            for (n, &a) in m.alpha.iter().enumerate() {
                page.put_pixel(
                    x + n as u32 % m.width,
                    y + n as u32 / m.width,
                    image::Luma([a]),
                );
            }
            evidence.push(serde_json::json!({"language":lang,"column":col,"input":value,"weight":weight,
                "px":size,"max_width":width,"max_lines":lines,"x":x,"y":y,"width":m.width,"height":m.height,
                "rtl":m.rtl,"clipped":m.clipped,"coverage":m.alpha.iter().map(|&v|v as u64).sum::<u64>()}));
        }
    }
    let mut png = File::create_new(out.join("masks.png")).unwrap();
    image::DynamicImage::ImageLuma8(page)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    serde_json::to_writer_pretty(File::create_new(out.join("masks.json")).unwrap(), &evidence)
        .unwrap();
}
