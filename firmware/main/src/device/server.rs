use super::*;
use std::{marker::PhantomData, sync::atomic::AtomicBool};

pub(super) const PORT: u16 = 3400;
static READY: AtomicBool = AtomicBool::new(false);

/// Only the HTTP server callback constructs a request. Methods borrow it for
/// its lifetime on the server task; no user data escapes to another task.
pub(super) struct Incoming<'a> {
    raw: *mut httpd_req_t,
    _borrow: PhantomData<&'a mut httpd_req_t>,
}
impl Incoming<'_> {
    fn uri(&self) -> String {
        unsafe { CStr::from_ptr((*self.raw).uri.as_ptr()) }
            .to_string_lossy()
            .into_owned()
    }
    fn size(&self) -> usize {
        unsafe { (*self.raw).content_len }
    }
    fn read(&mut self, bytes: &mut [u8]) -> Result<usize> {
        let n = unsafe { httpd_req_recv(self.raw, bytes.as_mut_ptr().cast(), bytes.len()) };
        if n <= 0 {
            Err("Upload interrupted".into())
        } else {
            Ok(n as usize)
        }
    }
    pub(super) fn reply(&mut self, status: &'static CStr, body: &[u8]) -> i32 {
        unsafe {
            httpd_resp_set_status(self.raw, status.as_ptr());
            httpd_resp_set_type(self.raw, c"text/plain".as_ptr());
            httpd_resp_send(self.raw, body.as_ptr().cast(), body.len() as isize)
        }
    }
    pub(super) fn ok(&mut self, text: &str) -> i32 {
        self.reply(c"200 OK", text.as_bytes())
    }
    pub(super) fn chunk(&mut self, data: &[u8]) -> i32 {
        unsafe {
            httpd_resp_set_type(self.raw, c"image/bmp".as_ptr());
            httpd_resp_send_chunk(self.raw, data.as_ptr().cast(), data.len() as isize)
        }
    }
    fn notify(&mut self, service: &str) -> i32 {
        let mut remaining = self.size();
        if remaining > 64 * 1024 {
            self.reply(c"413 Content Too Large", b"event too large");
            return -1;
        }
        let mut buf = [0u8; 512];
        while remaining != 0 {
            let n = remaining.min(buf.len());
            let Ok(n) = self.read(&mut buf[..n]) else {
                return -1;
            };
            remaining -= n;
        }
        // Sonos may send the first NOTIFY before SUBSCRIBE has returned its SID.
        events::notify(service);
        self.ok("")
    }
    fn upload(&mut self) -> i32 {
        let Ok(_radio) = network::reserve_radio() else {
            return self.reply(c"409 Conflict", b"Wi-Fi is busy");
        };
        match self.install() {
            Ok(()) => {
                self.ok("OTA complete, rebooting");
                // The response has been sent. Prevent new uploads until restart.
                delay(1000);
                unsafe { esp_restart() }
            }
            Err((status, e)) => self.reply(status, e.to_string().as_bytes()),
        }
    }
    fn install(&mut self) -> std::result::Result<(), (&'static CStr, Error)> {
        let part = unsafe { esp_ota_get_next_update_partition(ptr::null()) };
        let bad = c"400 Bad Request";
        let server = c"500 Internal Server Error";
        if part.is_null() {
            return Err((server, "No OTA partition configured".into()));
        }
        let mut remaining = self.size();
        if remaining == 0 {
            return Err((bad, "Empty body".into()));
        }
        if remaining > unsafe { (*part).size as usize } {
            return Err((c"413 Content Too Large", "Image exceeds partition".into()));
        }
        let mut handle = 0;
        let mut buffer = vec![0u8; 4096];
        check(
            unsafe { esp_ota_begin(part, remaining, &mut handle) },
            "Begin OTA",
        )
        .map_err(|e| (server, e))?;
        struct Upload(esp_ota_handle_t);
        impl Drop for Upload {
            fn drop(&mut self) {
                unsafe {
                    esp_ota_abort(self.0);
                }
            }
        }
        let guard = Upload(handle);
        while remaining != 0 {
            let n = remaining.min(buffer.len());
            let n = self.read(&mut buffer[..n]).map_err(|e| (bad, e))?;
            check(
                unsafe { esp_ota_write(handle, buffer.as_ptr().cast(), n) },
                "Write OTA",
            )
            .map_err(|e| (server, e))?;
            remaining -= n;
        }
        // IDF consumes the handle on both success and failure and checks the
        // signed image before we can switch the boot slot.
        std::mem::forget(guard);
        check(unsafe { esp_ota_end(handle) }, "Image rejected").map_err(|e| (bad, e))?;
        check(
            unsafe { esp_ota_set_boot_partition(part) },
            "Set boot partition",
        )
        .map_err(|e| (server, e))
    }
}
pub(super) fn firmware() -> (String, String) {
    unsafe {
        let part = esp_ota_get_running_partition();
        let app = esp_app_get_description();
        if part.is_null() || app.is_null() {
            return ("unknown".into(), "unknown".into());
        }
        (
            CStr::from_ptr((*app).version.as_ptr())
                .to_string_lossy()
                .into_owned(),
            CStr::from_ptr((*part).label.as_ptr())
                .to_string_lossy()
                .into_owned(),
        )
    }
}
pub(super) fn healthy() {
    // Keep rollback available if this build cannot accept a future update.
    if !READY.load(Ordering::Acquire) {
        return;
    }
    let mut state = 0;
    unsafe {
        let part = esp_ota_get_running_partition();
        if !part.is_null()
            && esp_ota_get_state_partition(part, &mut state) == 0
            && state == ESP_OTA_IMG_PENDING_VERIFY
        {
            if let Err(e) = check(esp_ota_mark_app_valid_cancel_rollback(), "Mark image valid") {
                log!("{e}")
            } else {
                log!("Image healthy, rollback cancelled")
            }
        }
    }
}
unsafe extern "C" fn route(raw: *mut httpd_req_t) -> i32 {
    let mut r = Incoming {
        raw,
        _borrow: PhantomData,
    };
    let uri = r.uri();
    let (path, query) = uri.split_once('?').unwrap_or((&uri, ""));
    if let Some(service) = path.strip_prefix("/notify/") {
        r.notify(service)
    } else if path == "/ota" {
        r.upload()
    } else {
        debug::handle(&mut r, path, query)
    }
}
pub(super) fn start() -> Result<()> {
    let mut config = unsafe { tab5_httpd_defaults() };
    config.server_port = PORT;
    config.uri_match_fn = Some(httpd_uri_match_wildcard);
    config.max_uri_handlers = 20;
    config.lru_purge_enable = true;
    config.stack_size = 16 * 1024;
    let mut server = ptr::null_mut();
    check(
        unsafe { httpd_start(&mut server, &config) },
        "Start HTTP server",
    )?;
    let register = |path: &'static CStr, method| {
        let uri = httpd_uri_t {
            uri: path.as_ptr(),
            method,
            handler: Some(route),
            ..Default::default()
        };
        check(
            unsafe { httpd_register_uri_handler(server, &uri) },
            "Register HTTP route",
        )
    };
    register(c"/ota", HTTP_POST)?;
    register(c"/notify/*", HTTP_NOTIFY)?;
    for path in debug::PATHS {
        register(path, HTTP_GET)?;
    }
    READY.store(true, Ordering::Release);
    Ok(())
}
