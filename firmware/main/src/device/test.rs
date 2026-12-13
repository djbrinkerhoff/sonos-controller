//! Host-only devices for exercising the real UI with LVGL's software renderer.
use crate::{Result, sys::*};
use std::{
    ffi::{CStr, CString},
    net::Ipv4Addr,
    ptr,
    sync::Mutex,
};
const CONFIG_TAB5_SETTINGS_PASSCODE: &[u8] = b"1234\0";
fn now() -> u64 {
    unsafe { u64::from(lv_tick_get()) }
}
macro_rules! log {
    ($($arg:tt)*) => { eprintln!($($arg)*) }
}
#[allow(dead_code)]
mod messages;
mod png;
mod ui;

mod worker {
    use super::*;
    pub(super) use messages::Command;
    pub(super) static COMMANDS: Mutex<Vec<Command>> = Mutex::new(Vec::new());
    pub(super) fn submit(c: Command) -> bool {
        COMMANDS.lock().unwrap().push(c);
        true
    }
    pub(super) fn preferred() -> &'static str {
        "Studio"
    }
    pub(super) fn poll() {}
}
mod artwork {
    use super::*;
    pub(super) use messages::{Job, Target};
    pub(super) static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
    pub(super) fn request(target: Target, ip: Ipv4Addr, uri: &str) -> bool {
        JOBS.lock().unwrap().push(Job {
            target,
            ip,
            uri: uri.into(),
            queued: now(),
        });
        true
    }
}
mod network {
    use super::*;
    pub(super) fn address() -> Option<Ipv4Addr> {
        Some(Ipv4Addr::LOCALHOST)
    }
    pub(super) fn online() -> bool {
        true
    }
}
mod display {
    pub(super) fn dark() -> bool {
        false
    }
}
mod server {
    pub(super) fn firmware() -> (String, String) {
        ("test-build".into(), "ota_0".into())
    }
}
mod storage {
    use super::*;
    pub(super) static SSID: Mutex<String> = Mutex::new(String::new());
    pub(super) fn get(key: &str) -> String {
        if key == "ssid" {
            SSID.lock().unwrap().clone()
        } else {
            String::new()
        }
    }
}
