//! Optional LVGL built-in ftrace output. Protect memory even if the
//! capture is left enabled through a long debug session.
use super::*;
const LIMIT: usize = 512 * 1024;
static TRACE: Mutex<Option<Vec<u8>>> = Mutex::new(None);
extern "C" fn micros() -> u64 {
    unsafe { esp_timer_get_time() as u64 }
}
unsafe extern "C" fn line(s: *const std::ffi::c_char) {
    if s.is_null() {
        return;
    }
    if let Ok(mut guard) = TRACE.try_lock()
        && let Some(bytes) = guard.as_mut()
    {
        let text = unsafe { CStr::from_ptr(s) }.to_bytes();
        if bytes.len() + text.len() <= LIMIT {
            bytes.extend_from_slice(text)
        }
    }
}
pub(super) fn capture(start: bool) -> Result<String> {
    unsafe {
        if start {
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(LIMIT)
                .map_err(|_| "Not enough memory for profiler")?;
            lv_profiler_builtin_uninit();
            let mut config = lv_profiler_builtin_config_t::default();
            lv_profiler_builtin_config_init(&mut config);
            config.tick_per_sec = 1_000_000;
            config.tick_get_cb = Some(micros);
            config.flush_cb = Some(line);
            *TRACE.lock().unwrap() = Some(bytes);
            lv_profiler_builtin_init(&config);
            lv_profiler_builtin_set_enable(true);
            return Ok("profiling".into());
        }
        lv_profiler_builtin_set_enable(false);
        lv_profiler_builtin_flush();
        let bytes = TRACE.lock().unwrap().take().unwrap_or_default();
        String::from_utf8(bytes).map_err(|_| "Invalid profiler text".into())
    }
}
