#![cfg(windows)]
//! Count only resources of this isolated Rust test process. No desktop/DC.
use kinno_windows::translation::windows_text::rasterize;
use windows_sys::Win32::System::Threading::{
    GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources, GetProcessHandleCount,
};

fn counts() -> [u32; 3] {
    let mut handles = 0;
    // SAFETY: the pseudo-handle denotes only this process. No real process
    // handle is opened here, and the count output points to a live u32.
    unsafe {
        let process = GetCurrentProcess();
        assert_ne!(GetProcessHandleCount(process, &mut handles), 0);
        [
            handles,
            GetGuiResources(process, GR_GDIOBJECTS),
            GetGuiResources(process, GR_USEROBJECTS),
        ]
    }
}

#[test]
fn repeated_shapes_keep_process_resources_bounded() {
    fn cycle() {
        for text in ["إعدادات", "כתוביות", "اردو", "বাংলা", "தமிழ்", "日本語"]
        {
            let text = format!("2026 · {text} \n{text} — {text}");
            for weight in [400, 700] {
                for lines in [1, 3] {
                    let m = rasterize(&text, weight, 25., 260, lines).unwrap();
                    assert_eq!(m.clipped, lines == 1);
                    std::hint::black_box(m);
                }
            }
        }
    }
    for _ in 0..4 {
        cycle()
    }
    let first = counts();
    let mut rounds = Vec::new();
    for _ in 0..4 {
        for _ in 0..8 {
            cycle()
        }
        rounds.push(counts());
    }
    println!(
        "Per-process handles, GDI and USER after 96 masks {first:?}. Four batches of 192 {rounds:?}."
    );
    // Allow finite background handle churn, never monotonic per-call growth.
    for observed in rounds {
        assert!(observed[0] <= first[0] + 4);
        assert!(observed[1] <= first[1] && observed[2] <= first[2]);
    }
}
