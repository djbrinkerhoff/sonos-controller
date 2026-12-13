//! Timing policy and the Tab5's landscape-to-portrait rotation.
pub const WIDTH: usize = 1280;
pub const HEIGHT: usize = 720;
pub const PIXELS: usize = WIDTH * HEIGHT;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Level {
    #[default]
    Awake,
    Dim,
    Off,
    Deep,
}
impl Level {
    pub fn dark(self) -> bool {
        matches!(self, Self::Off | Self::Deep)
    }
}
pub struct Timeouts {
    pub dim_sec: u32,
    pub off_sec: u32,
    pub deep_min: u32,
}
impl Timeouts {
    pub fn level(&self, idle_ms: u64, can_sleep: bool) -> Level {
        let off = u64::from(self.off_sec) * 1000;
        if idle_ms >= off {
            if can_sleep && idle_ms - off >= u64::from(self.deep_min) * 60_000 {
                Level::Deep
            } else {
                Level::Off
            }
        } else if idle_ms >= u64::from(self.dim_sec) * 1000 {
            Level::Dim
        } else {
            Level::Awake
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Band {
    // Coordinates in the rotated destination, dimensions in the source.
    pub dst_x: usize,
    pub dst_y: usize,
    pub width: usize,
    pub height: usize,
}
impl Band {
    pub fn new(x1: i32, y1: i32, x2: i32, y2: i32) -> Option<Self> {
        if x1 < 0 || y1 < 0 || x2 < x1 || y2 < y1 || x2 >= WIDTH as i32 || y2 >= HEIGHT as i32 {
            return None;
        }
        Some(Self {
            dst_x: y1 as usize,
            dst_y: WIDTH - 1 - x2 as usize,
            width: (x2 - x1 + 1) as usize,
            height: (y2 - y1 + 1) as usize,
        })
    }
    pub fn start(self) -> usize {
        self.dst_y * HEIGHT + self.dst_x
    }
    // The last row is partial. Never ask the cache driver to operate beyond
    // the framebuffer, including a band touching the bottom-right corner.
    pub fn span(self) -> usize {
        (self.width - 1) * HEIGHT + self.height
    }
    pub fn rotate(self, src: &[u16], dest: &mut [u16]) {
        assert_eq!(src.len(), self.width * self.height);
        for (column, row) in dest.chunks_mut(HEIGHT).take(self.width).enumerate() {
            for (y, pixel) in row[..self.height].iter_mut().enumerate() {
                *pixel = src[(y + 1) * self.width - 1 - column];
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wake_path_always_available() {
        let t = Timeouts {
            dim_sec: 60,
            off_sec: 180,
            deep_min: 10,
        };
        for (ms, expected) in [
            (0, Level::Awake),
            (59_999, Level::Awake),
            (60_000, Level::Dim),
            (179_999, Level::Dim),
            (180_000, Level::Off),
            (779_999, Level::Off),
            (780_000, Level::Deep),
        ] {
            assert_eq!(t.level(ms, true), expected);
        }
        assert_eq!(t.level(u64::MAX, false), Level::Off);
        assert_eq!(t.level(0, true), Level::Awake);
    }
    #[test]
    fn band_matches_ppa_geometry() {
        for (x, y) in [(0, 0), (1277, 0), (0, 718), (1277, 718), (81, 94)] {
            let b = Band::new(x, y, x + 2, y + 1).unwrap();
            assert!(b.start() + b.span() <= PIXELS);
            let mut out = vec![0; b.span()];
            b.rotate(&[1, 2, 3, 4, 5, 6], &mut out);
            assert_eq!(&out[..3], &[3, 6, 0]);
            assert_eq!(&out[HEIGHT..HEIGHT + 2], &[2, 5]);
            assert_eq!(&out[2 * HEIGHT..], &[1, 4]);
            assert_eq!(
                b.start() + 2 * HEIGHT,
                (WIDTH - 1 - x as usize) * HEIGHT + y as usize
            );
        }
        assert_eq!(Band::new(0, 0, 1279, 719).unwrap().span(), PIXELS);
        for (a, b, c, d) in [(-1, 0, 0, 0), (0, 0, 0, 720), (1, 1, 0, 0), (0, 0, 1280, 0)] {
            assert!(Band::new(a, b, c, d).is_none());
        }
    }
}
