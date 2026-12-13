//! Opt-in development endpoints. The notification and signed-update routes
//! are registered independently by the HTTP server.
use super::*;
use crate::model::View;
use server::Incoming;
use std::{collections::VecDeque, fmt::Write, sync::Mutex};
mod crash;
mod image;
mod perf;
#[cfg(tab5_profiler)]
mod profiler;

pub(super) const PATHS: &[&CStr] = if TAB5_DIAGNOSTICS == 0 {
    &[]
} else {
    &[
        c"/log",
        c"/crash",
        c"/power",
        c"/touch",
        c"/tasks",
        c"/screenshot",
        c"/panel",
        c"/perf",
        c"/ui",
        c"/tap",
        c"/drag",
        c"/ppa",
        c"/membench",
        #[cfg(tab5_profiler)]
        c"/profile",
    ]
};

const LOG_SIZE: usize = 32 * 1024;
static RING: Mutex<VecDeque<u8>> = Mutex::new(VecDeque::new());
#[unsafe(no_mangle)]
unsafe extern "C" fn tab5_append_log(bytes: *const u8, len: usize) {
    // Logging may be reentrant and may happen during an allocation.
    // Never wait for the reader, and never grow the ring after installation.
    let Ok(mut ring) = RING.try_lock() else {
        return;
    };
    let data = unsafe { std::slice::from_raw_parts(bytes, len.min(LOG_SIZE)) };
    let remove = (ring.len() + data.len()).saturating_sub(LOG_SIZE);
    ring.drain(..remove);
    ring.extend(data);
}

pub(super) fn init() {
    if TAB5_DIAGNOSTICS != 0 {
        RING.lock().unwrap().reserve_exact(LOG_SIZE);
        unsafe { tab5_capture_logs() }
    }
    crash::init();
}
pub(super) fn display_ready() {
    if TAB5_DIAGNOSTICS != 0
        && let Err(e) = display::locked(perf::install)
    {
        log!("{e}")
    }
}

fn value<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    query
        .split('&')
        .filter_map(|s| s.split_once('='))
        .find_map(|(k, v)| (k == key).then_some(v))
}
fn integer(query: &str, key: &str, range: std::ops::RangeInclusive<i32>) -> Result<i32> {
    value(query, key)
        .and_then(|s| s.parse().ok())
        .filter(|v| range.contains(v))
        .ok_or_else(|| format!("Invalid {key}").into())
}
fn power_test(query: &str) -> Result<String> {
    let has = |key| value(query, key).is_some();
    let mut out = String::new();
    if has("bl") {
        check(
            unsafe { bsp_display_brightness_set(integer(query, "bl", 0..=100)?) },
            "Brightness",
        )?
    }
    if let Some(mode) = value(query, "wifi") {
        let ps = match mode {
            "max" => WIFI_PS_MAX_MODEM,
            "min" => WIFI_PS_MIN_MODEM,
            "off" | "none" => WIFI_PS_NONE,
            _ => return Err("Use max, min or none".into()),
        };
        check(unsafe { esp_wifi_set_ps(ps) }, "Wi-Fi power mode")?;
    }
    if has("imu") {
        power::pause(integer(query, "imu", 0..=1)? == 0)
    }
    if has("exp") {
        out.push_str(&power::expanders())
    }
    if has("off") {
        display::force_off(integer(query, "off", 1..=2)? == 2);
        delay(300)
    }
    if has("pmode") {
        let mode = display::locked(display::power_mode)?;
        let _ = writeln!(out, "panel power mode 0x{mode:02x}");
    }
    if has("standby") {
        if !display::deep() {
            return Err("Standby needs the screen asleep".into());
        }
        let limit = integer(query, "standby", 5..=600)? as u64;
        let reason = power::standby(limit * 1000)?;
        let _ = writeln!(out, "standby woken by {reason}");
        for _ in 0..100 {
            if network::online() {
                break;
            }
            delay(100)
        }
    }
    let seconds = if has("s") {
        integer(query, "s", 1..=60)? as u32
    } else {
        10
    };
    delay(2000);
    out.push_str(&power::measure(seconds)?);
    Ok(out)
}
fn text(path: &str, query: &str) -> Result<String> {
    match path {
        "/log" => {
            let mut bytes = Vec::with_capacity(LOG_SIZE);
            bytes.extend(RING.lock().unwrap().iter().copied());
            return Ok(String::from_utf8_lossy(&bytes).into_owned());
        }
        "/crash" => return Ok(crash::last().into()),
        "/touch" => return Ok(display::trace()),
        "/power" => return power_test(query),
        "/tasks" => return perf::tasks(),
        "/perf" => {
            let mut report = perf::report()?;
            if value(query, "heap") == Some("1") {
                let ok = unsafe { heap_caps_check_integrity(MALLOC_CAP_INTERNAL, false) };
                let _ = writeln!(
                    report,
                    "Internal heap integrity: {}",
                    if ok { "OK" } else { "FAILED" }
                );
            }
            return Ok(report);
        }
        "/membench" => return perf::benchmark(),
        #[cfg(tab5_profiler)]
        "/profile" => {
            return display::locked(|| profiler::capture(value(query, "on") == Some("1")));
        }
        "/ui" => {
            let n = integer(query, "view", 0..=4)?;
            ui::post(ui::Update::Show(
                [
                    View::Now,
                    View::Favorites,
                    View::Queue,
                    View::Rooms,
                    View::Settings,
                ][n as usize],
            ));
        }
        "/ppa" => {
            let qos = if value(query, "qos").is_some() {
                Some(integer(query, "qos", 0..=15)? as u8)
            } else {
                None
            };
            return display::locked(|| Ok(display::stats(value(query, "cpu") == Some("1"), qos)));
        }
        "/tap" | "/drag" => {
            let x = integer(query, "x", 0..=1279)?;
            let y = integer(query, "y", 0..=719)?;
            let (dy, reads) = if path == "/drag" {
                let n = if value(query, "reads").is_some() {
                    integer(query, "reads", 2..=200)?
                } else {
                    20
                };
                (integer(query, "dy", -y..=719 - y)?, n)
            } else {
                (0, 3)
            };
            perf::tap(x, y, dy, reads)?;
        }
        _ => return Err("Unknown endpoint".into()),
    }
    Ok("ok\n".into())
}
pub(super) fn handle(r: &mut Incoming<'_>, path: &str, query: &str) -> i32 {
    if TAB5_DIAGNOSTICS == 0 {
        return r.reply(c"404 Not Found", b"Unavailable");
    }
    if matches!(path, "/screenshot" | "/panel") {
        return image::send(r, path == "/panel");
    }
    match text(path, query) {
        Ok(s) => r.ok(&s),
        Err(e) => r.reply(c"400 Bad Request", e.to_string().as_bytes()),
    }
}
