use super::*;
use std::sync::atomic::AtomicBool;

static READY: AtomicBool = AtomicBool::new(false);
struct Storage(nvs_handle_t);
impl Drop for Storage {
    fn drop(&mut self) {
        unsafe { nvs_close(self.0) }
    }
}
impl Storage {
    fn open(write: bool) -> Result<Self> {
        if !READY.load(Ordering::Acquire) {
            return Err("Settings storage is unavailable".into());
        }
        let mut handle = 0;
        let mode = if write { NVS_READWRITE } else { NVS_READONLY };
        check(
            unsafe { nvs_open(c"controller".as_ptr(), mode, &mut handle) },
            "Open controller settings",
        )?;
        Ok(Self(handle))
    }
}
pub(super) fn init() {
    // Never erase saved settings to recover a failed NVS initialization.
    if let Err(e) = check(
        unsafe { nvs_flash_init() },
        "NVS unavailable; settings preserved",
    ) {
        log!("{e}");
        return;
    }
    READY.store(true, Ordering::Release);
    if TAB5_FORGET != 0
        && let Ok(handle) = Storage::open(true)
    {
        unsafe {
            for key in [c"seed", c"speakers"] {
                nvs_erase_key(handle.0, key.as_ptr());
            }
            nvs_commit(handle.0);
        }
    }
}
pub(super) fn get(key: &str) -> String {
    let Ok(handle) = Storage::open(false) else {
        return String::new();
    };
    let Ok(key) = cstring(key) else {
        return String::new();
    };
    let mut len = 0;
    unsafe {
        if nvs_get_str(handle.0, key.as_ptr(), ptr::null_mut(), &mut len) != 0
            || !(1..=4096).contains(&len)
        {
            return String::new();
        }
        let mut buf = vec![0u8; len];
        if nvs_get_str(handle.0, key.as_ptr(), buf.as_mut_ptr().cast(), &mut len) != 0 {
            return String::new();
        }
        buf.truncate(len.saturating_sub(1));
        String::from_utf8(buf).unwrap_or_default()
    }
}
pub(super) fn save(entries: &[(&str, &str)]) -> Result<()> {
    let handle = Storage::open(true)?;
    for (key, value) in entries {
        check(
            unsafe { nvs_set_str(handle.0, cstring(key)?.as_ptr(), cstring(value)?.as_ptr()) },
            "Save setting",
        )?;
    }
    check(unsafe { nvs_commit(handle.0) }, "Commit settings")
}
