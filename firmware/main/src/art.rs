//! Square, pre-rounded RGB565 covers. No LVGL work occurs on the download task.
use crate::{Error, Result};
use std::net::Ipv4Addr;

pub const NOW: usize = 480;
pub const TILE: usize = 196;
pub const TILE_HEIGHT: usize = TILE + 80;
pub const BG: u32 = 0x0F1216;
pub const CACHE_TILES: usize = 16 * 1024 * 1024 / (TILE * TILE_HEIGHT * 2);

pub fn url(ip: Ipv4Addr, uri: &str, tile: bool) -> Result<String> {
    if uri.starts_with('/') {
        return Ok(format!("http://{ip}:1400{uri}"));
    }
    let Some((host, _)) = uri
        .strip_prefix("https://")
        .or_else(|| uri.strip_prefix("http://"))
        .and_then(|s| s.split_once('/'))
    else {
        return Err("Unsupported artwork URI".into());
    };
    if tile {
        if (host == "mzstatic.com" || host.ends_with(".mzstatic.com"))
            && let Some((dir, name)) = uri.rsplit_once('/')
            && name.contains('x')
            && name.contains('.')
        {
            return Ok(format!("{dir}/400x400cc.jpg"));
        }
        if host == "imgix.net" || host.ends_with(".imgix.net") {
            return Ok(format!(
                "{}?w=200&h=200&fit=crop&fm=png",
                uri.split('?').next().unwrap_or(uri)
            ));
        }
    }
    Ok(uri.into())
}

pub fn dimensions(w: usize, h: usize) -> Result<()> {
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        Err("Invalid artwork dimensions".into())
    } else {
        Ok(())
    }
}
fn rgb565(r: u32, g: u32, b: u32) -> u16 {
    (((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)) as u16
}
pub fn rgba(p: &[u8]) -> u16 {
    let a = u32::from(p[3]);
    let blend = |v: u8, bg: u32| (u32::from(v) * a + bg * (255 - a)) / 255;
    rgb565(blend(p[0], 0x1e), blend(p[1], 0x23), blend(p[2], 0x28))
}
pub fn grayscale(v: u8) -> u16 {
    let v = u32::from(v);
    rgb565(v, v, v)
}
fn weighted(p: [u16; 4], weights: [u32; 4], shift: u32, round: u32) -> u16 {
    let mut r = round;
    let mut g = round;
    let mut b = round;
    for (v, w) in p.into_iter().zip(weights) {
        r += u32::from(v >> 11) * w;
        g += u32::from((v >> 5) & 63) * w;
        b += u32::from(v & 31) * w;
    }
    (((r >> shift) << 11) | ((g >> shift) << 5) | (b >> shift)) as u16
}

pub struct Cover {
    pub side: usize,
    pub pixels: Vec<u16>,
}
impl Cover {
    /// Read only the centered square. A codec may supply padded image rows.
    pub fn prepare(
        width: usize,
        height: usize,
        tile: bool,
        mut pixel: impl FnMut(usize, usize) -> u16,
    ) -> Result<Self> {
        dimensions(width, height)?;
        let side = width.min(height);
        let (left, top) = ((width - side) / 2, (height - side) / 2);
        let mut pixels = buffer(side)?;
        for y in top..top + side {
            for x in left..left + side {
                pixels.push(pixel(x, y));
            }
        }
        let mut cover = Self { side, pixels };
        let (wanted, radius) = if tile { (TILE, 16) } else { (NOW, 24) };
        while cover.side >= wanted * 2 {
            cover.halve()
        }
        if cover.side != wanted {
            cover.resample(wanted)?;
        }
        cover.pixels.shrink_to_fit();
        cover.round(radius);
        Ok(cover)
    }
    fn halve(&mut self) {
        // In-place 2x2 box filter. Every source block is read before a
        // destination write can overlap it, even when the input side is odd.
        let w = self.side;
        let side = w / 2;
        for y in 0..side {
            for x in 0..side {
                let i = 2 * y * w + 2 * x;
                let p = &self.pixels;
                self.pixels[y * side + x] =
                    weighted([p[i], p[i + 1], p[i + w], p[i + w + 1]], [1; 4], 2, 2);
            }
        }
        self.side = side;
        self.pixels.truncate(side * side);
    }
    fn resample(&mut self, side: usize) -> Result<()> {
        let mut out = buffer(side)?;
        let w = self.side;
        let p = &self.pixels;
        let scale = ((w - 1) << 16) / (side - 1);
        let coord = |i: usize| {
            let n = i * scale;
            (n >> 16, ((n >> 16) + 1).min(w - 1), ((n >> 8) & 255) as u32)
        };
        for y in 0..side {
            let (y0, y1, v) = coord(y);
            for x in 0..side {
                let (x0, x1, u) = coord(x);
                out.push(weighted(
                    [
                        p[y0 * w + x0],
                        p[y0 * w + x1],
                        p[y1 * w + x0],
                        p[y1 * w + x1],
                    ],
                    [(256 - u) * (256 - v), u * (256 - v), (256 - u) * v, u * v],
                    16,
                    0,
                ));
            }
        }
        self.side = side;
        self.pixels = out;
        Ok(())
    }
    fn round(&mut self, radius: usize) {
        let w = self.side;
        for y in 0..radius {
            for x in 0..radius {
                let (dx, dy) = ((radius - x) as f32 - 0.5, (radius - y) as f32 - 0.5);
                let coverage = (radius as f32 - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0., 1.);
                if coverage >= 1. {
                    continue;
                }
                let a = (coverage * 256.) as u32;
                let mix = |c: u32, bg: u32| (c * a + (bg & 255) * (256 - a)) >> 8;
                for row in [y, w - 1 - y] {
                    for col in [x, w - 1 - x] {
                        let p = &mut self.pixels[row * w + col];
                        let raw = u32::from(*p);
                        *p = rgb565(
                            mix((raw >> 11) << 3, BG >> 16),
                            mix(((raw >> 5) & 63) << 2, BG >> 8),
                            mix((raw & 31) << 3, BG),
                        );
                    }
                }
            }
        }
    }
}
fn buffer(side: usize) -> Result<Vec<u16>> {
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(side * side)
        .map_err(|_| Error::from("Out of memory for decoded cover"))?;
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn url_and_size() {
        let ip = Ipv4Addr::new(10, 0, 0, 1);
        for (input, expected) in [
            ("/getaa?u=1", "http://10.0.0.1:1400/getaa?u=1"),
            (
                "https://a.mzstatic.com/b/800x800bb.jpg",
                "https://a.mzstatic.com/b/400x400cc.jpg",
            ),
            (
                "https://a.imgix.net/x?auto=format",
                "https://a.imgix.net/x?w=200&h=200&fit=crop&fm=png",
            ),
        ] {
            assert_eq!(url(ip, input, true).unwrap(), expected)
        }
        assert!(url(ip, "file:///a", false).is_err());
        assert!(dimensions(0, 1).is_err());
        assert!(dimensions(1, 4097).is_err());
    }
    #[test]
    fn square_crop_halves_and_rounds() {
        let c = Cover::prepare(402, 392, true, |x, _| {
            if (5..397).contains(&x) { 0xffff } else { 0 }
        })
        .unwrap();
        assert_eq!(c.pixels.len(), TILE * TILE);
        assert_eq!(c.pixels.capacity(), TILE * TILE);
        assert_eq!(c.pixels[100], 0xffff);
        assert_eq!(c.pixels[0], rgb565(15, 18, 22));
        assert_eq!(c.pixels[0], *c.pixels.last().unwrap());
        assert_eq!(rgba(&[255, 255, 255, 0]), rgb565(30, 35, 40));
        assert_eq!(rgba(&[255, 0, 0, 255]), 0xf800);
        let one = Cover::prepare(1, 2, false, |_, _| grayscale(128)).unwrap();
        assert_eq!(one.pixels[NOW], rgb565(15, 18, 22));
        assert_eq!(one.pixels[NOW * 100 + 20], grayscale(128));
    }
}
