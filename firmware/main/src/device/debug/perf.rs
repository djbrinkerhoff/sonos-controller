use super::*;

fn micros() -> i64 {
    unsafe { esp_timer_get_time() }
}
#[derive(Default, Clone, Copy)]
struct Frame {
    end: i64,
    elapsed: i64,
    flush: i64,
    bands: u32,
}
#[derive(Default, Clone, Copy)]
struct Touch {
    x: i32,
    y: i32,
    dy: i32,
    reads: i32,
    step: i32,
    down: i64,
    up: i64,
}
#[derive(Default)]
struct History {
    frames: VecDeque<Frame>,
    current: Frame,
    start: i64,
    flush_at: i64,
    band: lv_area_t,
    touch: Touch,
}
static HISTORY: Mutex<Option<History>> = Mutex::new(None);

unsafe extern "C" fn frame(e: *mut lv_event_t) {
    let code = unsafe { lv_event_get_code(e) };
    if !matches!(
        code,
        LV_EVENT_REFR_START | LV_EVENT_FLUSH_START | LV_EVENT_FLUSH_FINISH | LV_EVENT_REFR_READY
    ) {
        return;
    }
    let t = micros();
    let mut guard = HISTORY.lock().unwrap();
    let Some(h) = guard.as_mut() else { return };
    match code {
        LV_EVENT_REFR_START => {
            h.start = t;
            h.current = Frame::default()
        }
        LV_EVENT_FLUSH_START => {
            h.current.bands += 1;
            h.flush_at = t;
            let band = unsafe { lv_event_get_param(e) }.cast::<lv_area_t>();
            if !band.is_null() {
                h.band = unsafe { *band }
            }
        }
        LV_EVENT_FLUSH_FINISH => h.current.flush += t - h.flush_at,
        LV_EVENT_REFR_READY if h.current.bands > 0 => {
            h.current.end = t;
            h.current.elapsed = t - h.start;
            if h.frames.len() >= 128 {
                h.frames.pop_front();
            }
            h.frames.push_back(h.current);
        }
        _ => {}
    }
}
unsafe extern "C" fn virtual_read(_: *mut lv_indev_t, data: *mut lv_indev_data_t) {
    let mut guard = HISTORY.lock().unwrap();
    let Some(h) = guard.as_mut() else { return };
    let touch = &mut h.touch;
    let pressed = touch.step < touch.reads;
    if pressed && touch.step == 0 {
        touch.down = micros()
    }
    if !pressed && touch.down > 0 && touch.up == 0 {
        touch.up = micros()
    }
    unsafe {
        (*data).point.x = touch.y + touch.dy * touch.step / touch.reads.max(1);
        (*data).point.y = 1279 - touch.x;
        (*data).state = if pressed {
            LV_INDEV_STATE_PRESSED
        } else {
            LV_INDEV_STATE_RELEASED
        };
    }
    if pressed {
        touch.step += 1
    }
}
pub(super) fn install() -> Result<()> {
    unsafe {
        let input = lv_indev_create();
        if input.is_null() {
            return Err("Cannot create diagnostic pointer".into());
        }
        *HISTORY.lock().unwrap() = Some(History {
            frames: VecDeque::with_capacity(128),
            ..Default::default()
        });
        let disp = lv_display_get_default();
        lv_indev_set_type(input, LV_INDEV_TYPE_POINTER);
        lv_indev_set_display(input, disp);
        lv_indev_set_read_cb(input, Some(virtual_read));
        lv_display_add_event_cb(disp, Some(frame), LV_EVENT_ALL, ptr::null_mut());
    }
    Ok(())
}
pub(super) fn tap(x: i32, y: i32, dy: i32, reads: i32) -> Result<()> {
    let mut guard = HISTORY.lock().unwrap();
    let touch = &mut guard.as_mut().ok_or("Virtual touch unavailable")?.touch;
    if touch.reads > 0 && touch.up == 0 {
        return Err("Previous touch is still active".into());
    }
    *touch = Touch {
        x,
        y,
        dy,
        reads,
        ..Default::default()
    };
    Ok(())
}
pub(super) fn report() -> Result<String> {
    let (frames, band, touch) = {
        let guard = HISTORY.lock().unwrap();
        let h = guard.as_ref().ok_or("No display history")?;
        (h.frames.clone(), h.band, h.touch)
    };
    let n = frames.len();
    let total: i64 = frames.iter().map(|f| f.elapsed).sum();
    let worst = frames.iter().map(|f| f.elapsed).max().unwrap_or_default();
    let mut out = format!(
        "frames {n}  avg {:.1} ms  max {:.1} ms\n",
        total as f64 / 1000. / n.max(1) as f64,
        worst as f64 / 1000.
    );
    out.push_str(&display::locked(|| Ok(display::stats(false, None)))?);
    let _ = writeln!(
        out,
        "last band {}x{} at y={}, polled releases {}",
        band.x2 - band.x1 + 1,
        band.y2 - band.y1 + 1,
        band.y1,
        display::releases()
    );
    for (name, caps) in [
        ("DMA", MALLOC_CAP_DMA | MALLOC_CAP_INTERNAL),
        ("PSRAM", MALLOC_CAP_SPIRAM),
    ] {
        unsafe {
            let _ = writeln!(
                out,
                "{name} free {} KB of {} KB, low-water {} KB, largest block {} KB",
                heap_caps_get_free_size(caps) / 1024,
                heap_caps_get_total_size(caps) / 1024,
                heap_caps_get_minimum_free_size(caps) / 1024,
                heap_caps_get_largest_free_block(caps) / 1024
            );
        }
    }
    if touch.down > 0 && touch.up > 0 {
        let _ = writeln!(out, "last tap {} ms", (touch.up - touch.down) / 1000);
    }
    for f in frames {
        let _ = writeln!(
            out,
            "{:+8} ms  {} us  {} flushes ({} us)",
            (f.end - touch.down) / 1000,
            f.elapsed,
            f.bands,
            f.flush
        );
    }
    Ok(out)
}

pub(super) fn tasks() -> Result<String> {
    let count = unsafe { uxTaskGetNumberOfTasks() } + 8;
    let mut rows = vec![TaskStatus_t::default(); count as usize];
    let mut total = 0;
    let n = unsafe { uxTaskGetSystemState(rows.as_mut_ptr(), count, &mut total) };
    if n == 0 {
        return Err("Task snapshot unavailable".into());
    }
    // Task name pointers in the snapshot are borrowed and can go stale
    // after a task exits. Resolve long-lived task names by handle instead.
    let names = [
        c"sonos",
        c"events",
        c"artwork",
        c"motion",
        c"taskLVGL",
        c"wifi_retry",
        c"httpd",
        c"IDLE0",
        c"IDLE1",
        c"esp_timer",
        c"tiT",
        c"sys_evt",
    ];
    let known = names.map(|name| (unsafe { xTaskGetHandle(name.as_ptr()) }, name));
    let mut out = String::from("id   name              state  priority  stack free  CPU\n");
    for row in &rows[..n as usize] {
        let name = known
            .iter()
            .find(|(handle, _)| *handle == row.xHandle)
            .map_or("-", |(_, s)| s.to_str().unwrap_or("-"));
        let _ = writeln!(
            out,
            "{:<4} {name:17} {:5} {:9} {:11} {:5.1}%",
            row.xTaskNumber,
            row.eCurrentState,
            row.uxCurrentPriority,
            row.usStackHighWaterMark,
            f64::from(row.ulRunTimeCounter) * 100. / f64::from(total.max(1))
        );
    }
    Ok(out)
}

pub(super) fn benchmark() -> Result<String> {
    const ROW: usize = 392;
    const SIZE: usize = ROW * 196;
    struct Buf(*mut c_void);
    impl Drop for Buf {
        fn drop(&mut self) {
            unsafe { heap_caps_free(self.0) }
        }
    }
    let mut out = String::new();
    unsafe {
        let src = Buf(heap_caps_calloc(1, SIZE, MALLOC_CAP_SPIRAM));
        let dst = Buf(heap_caps_malloc(
            ROW + 8,
            MALLOC_CAP_DMA | MALLOC_CAP_INTERNAL,
        ));
        if src.0.is_null() || dst.0.is_null() {
            return Err("No memory for benchmark".into());
        }
        for method in ["LVGL", "Rust"] {
            for offset in [0, 2] {
                let start = micros();
                for _ in 0..10 {
                    for i in 0..196 {
                        let from = src.0.byte_add(i * ROW);
                        let to = dst.0.byte_add(offset);
                        if method == "LVGL" {
                            tab5_lv_copy(to, from, ROW)
                        } else {
                            ptr::copy_nonoverlapping(from.cast::<u8>(), to.cast::<u8>(), ROW)
                        }
                        std::hint::black_box(to);
                    }
                }
                let _ = writeln!(
                    out,
                    "{method} offset {offset}: {:.1} MB/s",
                    10. * SIZE as f64 / (micros() - start).max(1) as f64
                );
            }
        }
    }
    Ok(out)
}
