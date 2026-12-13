//! All unsafe vendor calls live in the device layer. Callbacks use owned messages
//! or atomics. No worker dereferences handles belonging to the LVGL task.
use crate::{Error, Result, sys::*};
use std::{
    ffi::{CStr, CString, c_void},
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};

fn now() -> u64 {
    unsafe { esp_timer_get_time() as u64 / 1000 }
}
fn delay(ms: u32) {
    unsafe { vTaskDelay(ticks(ms)) }
}
fn ticks(ms: u32) -> u32 {
    (u64::from(ms) * u64::from(CONFIG_FREERTOS_HZ))
        .div_ceil(1000)
        .min(u32::MAX as u64) as u32
}
fn cstring(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| "Text contains an embedded NUL".into())
}
fn log(text: &str) {
    if let Ok(s) = cstring(text) {
        unsafe { tab5_log(s.as_ptr()) }
    }
}
macro_rules! log {
    ($($arg:tt)*) => { $crate::device::log(&format!($($arg)*)) }
}
fn check(code: esp_err_t, what: &str) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        let reason = unsafe { CStr::from_ptr(esp_err_to_name(code)) }.to_string_lossy();
        Err(format!("{what}: {reason}").into())
    }
}
fn task(
    name: &'static CStr,
    stack: u32,
    priority: u32,
    entry: extern "C" fn(*mut c_void),
) -> Result<()> {
    // IDF measures stack sizes in bytes. All entries either loop or self-delete.
    if unsafe { tab5_start_task(Some(entry), name.as_ptr(), stack, priority) } == 1 {
        Ok(())
    } else {
        Err(format!("Cannot start {}", name.to_string_lossy()).into())
    }
}

// One event group per worker. The bit is a wakeup hint only. Data is always
// owned by a bounded Rust queue or an atomic, including on queue overflow.
struct Signal(AtomicPtr<c_void>);
impl Signal {
    const fn new() -> Self {
        Self(AtomicPtr::new(ptr::null_mut()))
    }
    fn init(&self) -> Result<()> {
        let group = unsafe { xEventGroupCreate() };
        if group.is_null() {
            return Err("Cannot create worker signal".into());
        }
        self.0.store(group.cast(), Ordering::Release);
        Ok(())
    }
    fn notify(&self) {
        let group = self.0.load(Ordering::Acquire);
        if !group.is_null() {
            unsafe {
                xEventGroupSetBits(group.cast(), 1);
            }
        }
    }
    fn wait(&self, ms: u32) {
        let group = self.0.load(Ordering::Acquire);
        assert!(!group.is_null());
        unsafe {
            xEventGroupWaitBits(group.cast(), 1, 1, 0, ticks(ms));
        }
    }
}

mod artwork;
mod debug;
mod display;
mod events;
mod http;
mod messages;
mod network;
mod png;
mod power;
mod server;
mod storage;
mod ui;
mod worker;
pub(super) fn boot() {
    debug::init();
    storage::init();
    let (version, slot) = server::firmware();
    log!(
        "Sonos {version}, partition {slot}, reset reason {}",
        unsafe { esp_reset_reason() }
    );
    if let Err(e) = display::start() {
        log!("Display setup failed: {e}");
        return;
    }
    if TAB5_SCAN != 0 {
        return;
    }
    debug::display_ready();
    let pm = esp_pm_config_t {
        max_freq_mhz: CONFIG_ESP_DEFAULT_CPU_FREQ_MHZ as i32,
        min_freq_mhz: 40,
        light_sleep_enable: false,
    };
    if let Err(e) = check(
        unsafe { esp_pm_configure((&raw const pm).cast()) },
        "Frequency scaling",
    ) {
        log!("{e}")
    }
    for result in [worker::start(), artwork::start()] {
        if let Err(e) = result {
            ui::error(&e.to_string())
        }
    }
}
