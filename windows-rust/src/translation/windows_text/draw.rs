//! A stateless IDWriteTextRenderer. DirectWrite walks shaped glyph runs
//! synchronously and passes the caller's private Canvas back to DrawGlyphRun.
//! Only coverage bytes cross the function boundary. No DC or drawing surface.
use super::{Layout, MAX_PIXELS, Mask};
use std::{ffi::c_void, ptr};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_NOINTERFACE, E_NOTIMPL, E_POINTER, S_OK},
        Graphics::DirectWrite::*,
    },
    core::{BOOL, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface},
};

struct Canvas {
    factory: IDWriteFactory2,
    stride: usize,
    rows: usize,
    alpha: Vec<u8>,
    scratch: Vec<u8>,
    remaining: usize,
    clipped: bool,
}

impl Canvas {
    unsafe fn run(
        &mut self,
        glyphs: &DWRITE_GLYPH_RUN,
        mode: DWRITE_MEASURING_MODE,
        x: f32,
        y: f32,
    ) -> Option<()> {
        if glyphs.glyphCount == 0 {
            return Some(());
        }
        if glyphs.glyphIndices.is_null() || !x.is_finite() || !y.is_finite() {
            return None;
        }
        // SAFETY: DirectWrite owns the shaped glyph indices until this
        // callback returns. Index 0 means system fallback still lacked a glyph.
        let ids =
            unsafe { std::slice::from_raw_parts(glyphs.glyphIndices, glyphs.glyphCount as usize) };
        if ids.contains(&0) {
            return None;
        }
        // SAFETY: the factory borrows the run only for the synchronous
        // analysis. Coordinates are device pixels, with an identity transform.
        let analysis = unsafe {
            self.factory
                .CreateGlyphRunAnalysis(
                    glyphs,
                    None,
                    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                    mode,
                    DWRITE_GRID_FIT_MODE_DEFAULT,
                    DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                    x,
                    y,
                )
                .ok()?
        };
        let kind = DWRITE_TEXTURE_ALIASED_1x1;
        // SAFETY: the grayscale analysis exposes a single byte per pixel.
        let mut bounds = unsafe { analysis.GetAlphaTextureBounds(kind).ok()? };
        if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
            return Some(());
        }
        if bounds.left < 0
            || bounds.top < 0
            || bounds.right > self.stride as i32
            || bounds.bottom > self.rows as i32
        {
            self.clipped = true
        }
        bounds.left = bounds.left.max(0);
        bounds.top = bounds.top.max(0);
        bounds.right = bounds.right.min(self.stride as i32);
        bounds.bottom = bounds.bottom.min(self.rows as i32);
        if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
            return Some(());
        }
        let w = (bounds.right - bounds.left) as usize;
        let h = (bounds.bottom - bounds.top) as usize;
        let len = w.checked_mul(h)?;
        self.remaining = self.remaining.checked_sub(len)?;
        self.scratch.resize(len, 0);
        // SAFETY: bounds is clipped to the validated buffer, scratch is
        // exactly width * height bytes, and the call retains neither pointer.
        unsafe {
            analysis
                .CreateAlphaTexture(kind, &bounds, &mut self.scratch)
                .ok()?
        };
        for (i, row) in self.scratch.chunks_exact(w).enumerate() {
            let start = (bounds.top as usize + i) * self.stride + bounds.left as usize;
            for (dst, &src) in self.alpha[start..start + w].iter_mut().zip(row) {
                // Source over, including overlapping marks and fallback runs.
                *dst = src + ((*dst as u16 * (255 - src as u16) + 127) / 255) as u8;
            }
        }
        Some(())
    }

    fn finish(mut self, limit: usize, rtl: bool) -> Option<Mask> {
        let mut left = self.stride;
        let mut right = 0;
        let mut top = self.rows;
        let mut bottom = 0;
        for (y, row) in self.alpha.chunks_exact(self.stride).enumerate() {
            if let Some(first) = row.iter().position(|&a| a != 0) {
                top = top.min(y);
                bottom = y + 1;
                left = left.min(first);
                right = right.max(row.iter().rposition(|&a| a != 0)? + 1);
            }
        }
        if top >= bottom || left >= right {
            return None;
        }
        let width = (right - left).min(limit);
        if width < right - left {
            self.clipped = true;
            if rtl {
                left = right - width;
            }
        }
        let height = bottom - top;
        let mut alpha = Vec::with_capacity(width * height);
        for y in top..bottom {
            let start = y * self.stride + left;
            alpha.extend_from_slice(&self.alpha[start..start + width]);
        }
        Some(Mask {
            width: width as u32,
            height: height as u32,
            alpha,
            rtl,
            clipped: self.clipped,
        })
    }
}

type This = *mut c_void;
type Context = *const c_void;

// The renderer is an immutable singleton without any owned state. Its single
// vtable pointer has process lifetime. The client context is never retained.
static RENDERER: &IDWriteTextRenderer_Vtbl = &IDWriteTextRenderer_Vtbl {
    base__: IDWritePixelSnapping_Vtbl {
        base__: IUnknown_Vtbl {
            QueryInterface: query,
            AddRef: add_ref,
            Release: release,
        },
        IsPixelSnappingDisabled: snap,
        GetCurrentTransform: transform,
        GetPixelsPerDip: scale,
    },
    DrawGlyphRun: draw,
    DrawUnderline: underline,
    DrawStrikethrough: strike,
    DrawInlineObject: inline,
};

unsafe extern "system" fn query(this: This, iid: *const GUID, out: *mut This) -> HRESULT {
    if iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM supplies valid pointers to a GUID and output interface slot.
    unsafe {
        *out = ptr::null_mut();
        if [
            IUnknown::IID,
            IDWritePixelSnapping::IID,
            IDWriteTextRenderer::IID,
        ]
        .contains(&*iid)
        {
            *out = this;
            add_ref(this);
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}
unsafe extern "system" fn add_ref(_: This) -> u32 {
    2
}
unsafe extern "system" fn release(_: This) -> u32 {
    1
}
unsafe extern "system" fn snap(_: This, _: Context, out: *mut BOOL) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: writable output from DirectWrite.
    unsafe { *out = BOOL(0) }
    S_OK
}
unsafe extern "system" fn scale(_: This, _: Context, out: *mut f32) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: writable output from DirectWrite.
    unsafe { *out = 1. }
    S_OK
}
unsafe extern "system" fn transform(_: This, _: Context, out: *mut DWRITE_MATRIX) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: writable output from DirectWrite.
    unsafe {
        *out = DWRITE_MATRIX {
            m11: 1.,
            m22: 1.,
            ..Default::default()
        }
    }
    S_OK
}
unsafe extern "system" fn draw(
    _: This,
    context: Context,
    x: f32,
    y: f32,
    mode: DWRITE_MEASURING_MODE,
    glyphs: *const DWRITE_GLYPH_RUN,
    _: *const DWRITE_GLYPH_RUN_DESCRIPTION,
    _: This,
) -> HRESULT {
    if context.is_null() || glyphs.is_null() {
        return E_POINTER;
    }
    // SAFETY: render passes a unique Canvas to synchronous Draw. No inline
    // content or client effects can re-enter this callback. Never unwind to COM.
    let result = std::panic::catch_unwind(|| unsafe {
        (&mut *context.cast_mut().cast::<Canvas>()).run(&*glyphs, mode, x, y)
    });
    if matches!(result, Ok(Some(()))) {
        S_OK
    } else {
        E_FAIL
    }
}
// Plain labels have no decorations or embedded objects.
unsafe extern "system" fn underline(
    _: This,
    _: Context,
    _: f32,
    _: f32,
    _: *const DWRITE_UNDERLINE,
    _: This,
) -> HRESULT {
    E_NOTIMPL
}
unsafe extern "system" fn strike(
    _: This,
    _: Context,
    _: f32,
    _: f32,
    _: *const DWRITE_STRIKETHROUGH,
    _: This,
) -> HRESULT {
    E_NOTIMPL
}
unsafe extern "system" fn inline(
    _: This,
    _: Context,
    _: f32,
    _: f32,
    _: This,
    _: BOOL,
    _: BOOL,
    _: This,
) -> HRESULT {
    E_NOTIMPL
}

pub(super) fn render(
    factory: IDWriteFactory2,
    layout: Layout,
    limit: u32,
    pad: u32,
    rtl: bool,
    clipped: bool,
) -> Option<Mask> {
    let m = layout.metrics;
    let stride = (m.width.ceil().min(limit as f32) as usize).checked_add(2 * pad as usize)?;
    let rows = (m.height.ceil() as usize).checked_add(2 * pad as usize)?;
    let len = stride.checked_mul(rows)?;
    if len == 0 || len > MAX_PIXELS {
        return None;
    }
    let mut canvas = Canvas {
        factory,
        stride,
        rows,
        alpha: vec![0; len],
        scratch: Vec::new(),
        remaining: MAX_PIXELS * 4,
        clipped,
    };
    let raw = ptr::from_ref(&RENDERER).cast_mut().cast();
    let context = ptr::from_mut(&mut canvas).cast();
    // SAFETY: RENDERER stores the exact generated interface vtable pointer.
    // Draw invokes callbacks in order while canvas and all interfaces live.
    unsafe {
        let renderer = IDWriteTextRenderer::from_raw_borrowed(&raw)?;
        layout
            .inner
            .Draw(
                Some(context),
                renderer,
                pad as f32 - m.left,
                pad as f32 - m.top,
            )
            .ok()?;
    }
    canvas.finish(limit as usize, rtl)
}
