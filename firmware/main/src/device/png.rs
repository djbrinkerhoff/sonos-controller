use super::*;
use crate::art::{self, Cover};
use std::slice;

// LVGL's lodepng returns a draw buffer, not a malloc'ed RGBA array.
struct Png(*mut lv_draw_buf_t);
impl Drop for Png {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { lv_draw_buf_destroy(self.0) }
        }
    }
}
pub(super) fn decode(bytes: &[u8], tile: bool, available: usize) -> Result<Cover> {
    let header = bytes.get(16..24).ok_or("Short PNG header")?;
    let w = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
    let h = u32::from_be_bytes(header[4..].try_into().unwrap()) as usize;
    art::dimensions(w, h)?;
    if w * h * 4 > available {
        return Err("Out of PSRAM for PNG".into());
    }
    let (mut width, mut height, mut out) = (0, 0, ptr::null_mut());
    let code = unsafe {
        lodepng_decode32(
            &mut out,
            &mut width,
            &mut height,
            bytes.as_ptr(),
            bytes.len(),
        )
    };
    let buffer = Png(out.cast());
    if code != 0 || out.is_null() || (width as usize, height as usize) != (w, h) {
        return Err(format!("PNG decode failed ({code})").into());
    }
    let decoded = unsafe { &*buffer.0 };
    let stride = decoded.header.stride() as usize;
    if decoded.data.is_null() || stride < w * 4 || stride * h > decoded.data_size as usize {
        return Err("Invalid PNG buffer".into());
    }
    let pixels = unsafe { slice::from_raw_parts(decoded.data, stride * h) };
    Cover::prepare(w, h, tile, |x, y| art::rgba(&pixels[y * stride + x * 4..]))
}
