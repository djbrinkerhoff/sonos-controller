//! Some Tab5 panels lose the release interrupt. Poll only while pressed.
use super::*;
use std::{
    collections::VecDeque,
    fmt::Write,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32},
    },
};

static READ: OnceLock<lv_indev_read_cb_t> = OnceLock::new();
static POLLING: AtomicBool = AtomicBool::new(false);
static RELEASES: AtomicU32 = AtomicU32::new(0);
static TRACE: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
struct Entry {
    ms: u32,
    kind: char,
    x: i32,
    y: i32,
    pressed: bool,
}
fn record(kind: char, x: i32, y: i32, pressed: bool) {
    let mut q = TRACE.lock().unwrap();
    if q.len() == 96 {
        q.pop_front();
    }
    q.push_back(Entry {
        ms: unsafe { lv_tick_get() },
        kind,
        x,
        y,
        pressed,
    });
}
unsafe extern "C" fn read(input: *mut lv_indev_t, data: *mut lv_indev_data_t) {
    unsafe {
        if let Some(Some(f)) = READ.get() {
            f(input, data)
        }
        let p = &*data;
        record(
            if POLLING.load(Ordering::Relaxed) {
                'p'
            } else {
                'i'
            },
            p.point.x,
            p.point.y,
            p.state == LV_INDEV_STATE_PRESSED,
        );
    }
}
unsafe extern "C" fn event(e: *mut lv_event_t) {
    let kind = match unsafe { lv_event_get_code(e) } {
        LV_EVENT_PRESSED => 'P',
        LV_EVENT_RELEASED => 'R',
        LV_EVENT_CLICKED => 'C',
        LV_EVENT_PRESS_LOST => 'L',
        LV_EVENT_SCROLL_BEGIN => 'S',
        LV_EVENT_LONG_PRESSED => 'G',
        _ => return,
    };
    record(kind, 0, 0, false)
}
unsafe extern "C" fn guard(timer: *mut lv_timer_t) {
    unsafe {
        let input = lv_timer_get_user_data(timer).cast();
        if lv_indev_get_state(input) != LV_INDEV_STATE_PRESSED {
            return;
        }
        POLLING.store(true, Ordering::Relaxed);
        lv_indev_read(input);
        POLLING.store(false, Ordering::Relaxed);
        if lv_indev_get_state(input) == LV_INDEV_STATE_RELEASED {
            RELEASES.fetch_add(1, Ordering::Relaxed);
        }
    }
}
pub(in crate::device) fn trace() -> String {
    let mut out = String::new();
    let q = TRACE.lock().unwrap();
    if let Some(start) = q.front() {
        for e in q.iter() {
            let t = e.ms.wrapping_sub(start.ms);
            let _ = writeln!(
                out,
                "{t:7} {} {} ({},{})",
                e.kind, e.pressed as u8, e.x, e.y
            );
        }
    }
    out
}
pub(in crate::device) fn releases() -> u32 {
    RELEASES.load(Ordering::Relaxed)
}
pub(super) fn install(input: *mut lv_indev_t) -> Result<()> {
    unsafe {
        if TAB5_DIAGNOSTICS != 0 {
            let reader = lv_indev_get_read_cb(input);
            if reader.is_some() && READ.set(reader).is_ok() {
                lv_indev_set_read_cb(input, Some(read))
            }
            lv_indev_add_event_cb(input, Some(event), LV_EVENT_ALL, ptr::null_mut());
        }
        if lv_indev_get_mode(input) == LV_INDEV_MODE_EVENT
            && lv_timer_create(Some(guard), 15, input.cast()).is_null()
        {
            return Err("Cannot start touch timer".into());
        }
    }
    Ok(())
}
