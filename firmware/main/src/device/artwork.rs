use super::*;
use crate::art::{self, Cover};
use std::{collections::VecDeque, net::Ipv4Addr, slice, sync::Mutex};

pub(super) use super::messages::{Job, Target};
static SIGNAL: Signal = Signal::new();
static NOW: Mutex<Option<Job>> = Mutex::new(None);
static TILES: Mutex<VecDeque<Job>> = Mutex::new(VecDeque::new());

pub(super) fn request(target: Target, ip: Ipv4Addr, uri: &str) -> bool {
    let job = Job {
        target,
        uri: uri.into(),
        ip,
        queued: now(),
    };
    match job.target {
        Target::Now(_) => *NOW.lock().unwrap() = Some(job),
        Target::Tile { .. } => {
            let mut q = TILES.lock().unwrap();
            if q.len() >= 8 {
                return false;
            }
            q.push_back(job);
        }
    }
    SIGNAL.notify();
    true
}
pub(super) fn start() -> Result<()> {
    SIGNAL.init()?;
    task(c"artwork", 16 * 1024, 2, run)
}
extern "C" fn run(_: *mut c_void) {
    let mut jpeg = Jpeg(ptr::null_mut());
    loop {
        let job = NOW
            .lock()
            .unwrap()
            .take()
            .or_else(|| TILES.lock().unwrap().pop_front());
        let Some(job) = job else {
            SIGNAL.wait(u32::MAX);
            continue;
        };
        let tile = matches!(job.target, Target::Tile { .. });
        if tile && display::dark() || now() - job.queued > 20_000 {
            continue;
        }
        match fetch(&job, tile, &mut jpeg) {
            Ok(art) => ui::post(ui::Update::Art(job, art)),
            Err(e) => log!("Artwork: {e}"),
        }
    }
}
fn fetch(job: &Job, tile: bool, jpeg: &mut Jpeg) -> Result<Cover> {
    let url = art::url(job.ip, &job.uri, tile)?;
    let response = http::exchange(&url, HTTP_METHOD_GET, &[], None, 1024 * 1024)?;
    if response.status != 200 {
        return Err(format!("Artwork HTTP {}", response.status).into());
    }
    let bytes = response.body.as_slice();
    match bytes {
        [0xff, 0xd8, ..] => jpeg.decode(bytes, tile),
        [0x89, b'P', b'N', b'G', ..] => {
            let available = unsafe { heap_caps_get_largest_free_block(MALLOC_CAP_SPIRAM) };
            png::decode(bytes, tile, available)
        }
        _ => Err("Unsupported artwork format".into()),
    }
}

struct Jpeg(jpeg_decoder_handle_t);
struct DecodeBuffer(*mut c_void);
impl Drop for DecodeBuffer {
    fn drop(&mut self) {
        unsafe { heap_caps_free(self.0) }
    }
}
impl Jpeg {
    fn decode(&mut self, bytes: &[u8], tile: bool) -> Result<Cover> {
        let len = bytes.len() as u32;
        let mut info = jpeg_decode_picture_info_t::default();
        check(
            unsafe { jpeg_decoder_get_info(bytes.as_ptr(), len, &mut info) },
            "JPEG header",
        )?;
        let (w, h) = (info.width as usize, info.height as usize);
        art::dimensions(w, h)?;
        if self.0.is_null() {
            let cfg = jpeg_decode_engine_cfg_t {
                timeout_ms: 1000,
                ..Default::default()
            };
            let mut engine = ptr::null_mut();
            check(
                unsafe { jpeg_new_decoder_engine(&cfg, &mut engine) },
                "JPEG engine",
            )?;
            self.0 = engine;
        }
        let gray = info.sample_method == JPEG_DOWN_SAMPLING_GRAY;
        let size = w.next_multiple_of(16) * h.next_multiple_of(16) * if gray { 1 } else { 2 };
        let alloc = jpeg_decode_memory_alloc_cfg_t {
            buffer_direction: JPEG_DEC_ALLOC_OUTPUT_BUFFER,
        };
        let mut capacity = 0;
        let buffer = DecodeBuffer(unsafe { jpeg_alloc_decoder_mem(size, &alloc, &mut capacity) });
        if buffer.0.is_null() || capacity < size {
            return Err("Out of PSRAM for JPEG".into());
        }
        let cfg = jpeg_decode_cfg_t {
            output_format: if gray {
                JPEG_DECODE_OUT_FORMAT_GRAY
            } else {
                JPEG_DECODE_OUT_FORMAT_RGB565
            },
            rgb_order: JPEG_DEC_RGB_ELEMENT_ORDER_BGR,
            conv_std: JPEG_YUV_RGB_CONV_STD_BT601,
        };
        let mut count = 0;
        check(
            unsafe {
                jpeg_decoder_process(
                    self.0,
                    &cfg,
                    bytes.as_ptr(),
                    len,
                    buffer.0.cast(),
                    capacity as u32,
                    &mut count,
                )
            },
            "JPEG decode",
        )?;
        let count = count as usize;
        if count > capacity {
            return Err("Invalid JPEG size".into());
        }
        // The P4 rounds scanlines to 8- or 16-pixel MCU boundaries. For
        // grayscale it doesn't report the factor, so match the returned size.
        let raw = unsafe { slice::from_raw_parts(buffer.0.cast::<u8>(), count) };
        if gray {
            let stride = [8, 16]
                .into_iter()
                .map(|align| w.next_multiple_of(align))
                .find(|stride| {
                    [8, 16]
                        .into_iter()
                        .any(|a| stride * h.next_multiple_of(a) == count)
                })
                .ok_or("JPEG gray size mismatch")?;
            art::Cover::prepare(w, h, tile, |x, y| art::grayscale(raw[y * stride + x]))
        } else {
            let stride = if matches!(
                info.sample_method,
                JPEG_DOWN_SAMPLING_YUV422 | JPEG_DOWN_SAMPLING_YUV420
            ) {
                w.next_multiple_of(16)
            } else {
                w.next_multiple_of(8)
            };
            let rows = h.next_multiple_of(if info.sample_method == JPEG_DOWN_SAMPLING_YUV420 {
                16
            } else {
                8
            });
            if count != stride * rows * 2 {
                return Err("JPEG size mismatch".into());
            }
            Cover::prepare(w, h, tile, |x, y| {
                let i = 2 * (y * stride + x);
                u16::from_le_bytes([raw[i], raw[i + 1]])
            })
        }
    }
}
