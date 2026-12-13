//! Synchronous IDF HTTP client. A separate handle owns each exchange,
//! including the header-only GENA case where Sonos omits Content-Length.
use super::*;
use crate::sonos::{MAX_XML, Request};
use std::{slice, sync::Mutex};

struct Handle(esp_http_client_handle_t);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            esp_http_client_cleanup(self.0);
        }
    }
}

#[derive(Default)]
pub(super) struct Reply {
    pub status: i32,
    pub body: Vec<u8>,
    pub sid: String,
    pub timeout: String,
    limit: usize,
    failure: Option<&'static str>,
}
impl Reply {
    fn push(&mut self, chunk: &[u8]) {
        if self.failure.is_some() {
            return;
        }
        if chunk.len() > self.limit.saturating_sub(self.body.len()) {
            self.failure = Some("Response exceeds device memory limit");
        } else if self.body.try_reserve(chunk.len()).is_err() {
            self.failure = Some("Out of memory for response");
        } else {
            self.body.extend_from_slice(chunk)
        }
    }
}

unsafe extern "C" fn event(e: *mut esp_http_client_event_t) -> i32 {
    // The callback runs synchronously on perform/fetch_headers/cleanup.
    let e = unsafe { &*e };
    let out = unsafe { &mut *e.user_data.cast::<Reply>() };
    match e.event_id {
        HTTP_EVENT_ON_DATA if e.data_len > 0 && out.limit != 0 => {
            let data = unsafe { slice::from_raw_parts(e.data.cast::<u8>(), e.data_len as usize) };
            out.push(data);
        }
        HTTP_EVENT_ON_HEADER
            if !e.header_key.is_null() && !e.header_value.is_null() && out.limit == 0 =>
        {
            let key = unsafe { CStr::from_ptr(e.header_key) }.to_bytes();
            let value = unsafe { CStr::from_ptr(e.header_value) }.to_string_lossy();
            if key.eq_ignore_ascii_case(b"sid") {
                out.sid = value.into_owned()
            } else if key.eq_ignore_ascii_case(b"timeout") {
                out.timeout = value.into_owned()
            }
        }
        _ => {}
    }
    if out.failure.is_some() { -1 } else { 0 }
}

pub(super) fn exchange(
    url: &str,
    method: esp_http_client_method_t,
    headers: &[(&CStr, &str)],
    payload: Option<&str>,
    limit: usize,
) -> Result<Reply> {
    if !network::online() {
        return Err("Wi-Fi is disconnected".into());
    }
    let url = cstring(url)?;
    let mut reply = Reply {
        limit,
        ..Default::default()
    };
    let art = method == HTTP_METHOD_GET;
    let mut config = esp_http_client_config_t {
        url: url.as_ptr(),
        method,
        timeout_ms: 5000,
        buffer_size: 4096,
        event_handler: Some(event),
        user_data: ptr::from_mut(&mut reply).cast(),
        disable_auto_redirect: !art,
        max_redirection_count: 3,
        max_authorization_retries: -1,
        ..Default::default()
    };
    if art {
        config.crt_bundle_attach = Some(esp_crt_bundle_attach);
    }
    unsafe {
        let raw = esp_http_client_init(&config);
        if raw.is_null() {
            return Err("HTTP allocation failed".into());
        }
        let client = Handle(raw);
        for (key, value) in headers {
            if value.contains(['\r', '\n']) {
                return Err("Invalid HTTP header".into());
            }
            check(
                esp_http_client_set_header(raw, key.as_ptr(), cstring(value)?.as_ptr()),
                "HTTP header",
            )?;
        }
        if let Some(body) = payload {
            check(
                esp_http_client_set_post_field(raw, body.as_ptr().cast(), body.len() as i32),
                "SOAP body",
            )?;
        }
        let result = if limit == 0 {
            check(esp_http_client_open(raw, 0), "Subscription connection")?;
            if esp_http_client_fetch_headers(raw) < 0 {
                return Err("Missing subscription headers".into());
            }
            0
        } else {
            esp_http_client_perform(raw)
        };
        let status = esp_http_client_get_status_code(raw);
        drop(client); // no more callbacks may borrow reply after this point
        reply.status = status;
        if let Some(reason) = reply.failure {
            return Err(reason.into());
        }
        check(result, "HTTP request failed")?;
    }
    Ok(reply)
}

pub(super) fn soap(request: &Request) -> Result<String> {
    let url = format!("http://{}:1400{}", request.ip, request.path);
    let action = format!("\"{}#{}\"", request.service, request.action);
    let reply = exchange(
        &url,
        HTTP_METHOD_POST,
        &[
            (c"Content-Type", "text/xml; charset=\"utf-8\""),
            (c"SOAPACTION", &action),
        ],
        Some(&request.body),
        MAX_XML,
    )?;
    static STATS: Mutex<(u64, u32, usize)> = Mutex::new((0, 0, 0));
    {
        let mut stats = STATS.lock().unwrap();
        let t = now();
        if stats.0 == 0 {
            stats.0 = t
        }
        stats.1 += 1;
        stats.2 += reply.body.len();
        if t - stats.0 >= 60_000 {
            log!(
                "soap: {} calls, {} KB in the last {} s",
                stats.1,
                stats.2 / 1024,
                (t - stats.0) / 1000
            );
            *stats = (t, 0, 0);
        }
    }
    if !matches!(reply.status, 200 | 500) {
        return Err(format!("Speaker HTTP error {}", reply.status).into());
    }
    String::from_utf8(reply.body).map_err(|_| "Invalid speaker response encoding".into())
}
