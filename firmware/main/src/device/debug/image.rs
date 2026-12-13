//! Snapshot under the LVGL lock, then release it before the first network
//! write. The UI can continue updating while a slow client reads the BMP.
use super::*;
use crate::screen::{HEIGHT, PIXELS, WIDTH};
fn screenshot() -> Result<Vec<u16>> {
    unsafe {
        let buf = lv_snapshot_take(lv_screen_active(), LV_COLOR_FORMAT_RGB565);
        if buf.is_null() {
            return Err("Snapshot allocation failed".into());
        }
        let header = &(*buf).header;
        let stride = header.stride() as usize;
        let mut out = Vec::new();
        let ok = header.w() as usize == WIDTH
            && header.h() as usize == HEIGHT
            && stride >= WIDTH * 2
            && !(*buf).data.is_null()
            && (*buf).data_size as usize >= stride * HEIGHT
            && out.try_reserve_exact(PIXELS).is_ok();
        if ok {
            for y in 0..HEIGHT {
                let row = (*buf).data.add(stride * y).cast::<u16>();
                out.extend_from_slice(std::slice::from_raw_parts(row, WIDTH));
            }
        }
        lv_draw_buf_destroy(buf);
        if ok {
            Ok(out)
        } else {
            Err("Cannot copy snapshot".into())
        }
    }
}
pub(super) fn send(r: &mut Incoming<'_>, panel: bool) -> i32 {
    let pixels = match display::locked(if panel { display::snapshot } else { screenshot }) {
        Ok(p) => p,
        Err(e) => return r.reply(c"503 Service Unavailable", e.to_string().as_bytes()),
    };
    let mut header = [0u8; 54];
    header[..2].copy_from_slice(b"BM");
    // Negative height encodes top-down rows. Tab5 rows already align to 4.
    for (offset, value) in [
        (2, (54 + PIXELS * 3) as i32),
        (10, 54),
        (14, 40),
        (18, WIDTH as i32),
        (22, -(HEIGHT as i32)),
        (34, (PIXELS * 3) as i32),
    ] {
        header[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    header[26] = 1;
    header[28] = 24;
    if r.chunk(&header) != 0 {
        return -1;
    }
    let mut row = vec![0u8; WIDTH * 3];
    for scanline in pixels.chunks_exact(WIDTH) {
        for (&pixel, bgr) in scanline.iter().zip(row.chunks_exact_mut(3)) {
            let b = ((pixel & 31) << 3) as u8;
            let g = (((pixel >> 5) & 63) << 2) as u8;
            let red = ((pixel >> 11) << 3) as u8;
            bgr.copy_from_slice(&[b | b >> 5, g | g >> 6, red | red >> 5]);
        }
        if r.chunk(&row) != 0 {
            return -1;
        }
    }
    r.chunk(&[])
}
