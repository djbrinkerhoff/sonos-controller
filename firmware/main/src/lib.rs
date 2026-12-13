pub mod sonos;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Preempted,
    Fault(String),
    Message(String),
}

impl From<String> for Error {
    fn from(s: String) -> Self {
        Self::Message(s)
    }
}
impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Self::Message(s.into())
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Fault(s) | Self::Message(s) => s,
            Self::Preempted => "Read interrupted by a queued command",
        })
    }
}
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(any(feature = "device", all(test, feature = "ui-test")))]
#[allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    unsafe_op_in_unsafe_fn,
    unnecessary_transmutes,
    clippy::all
)]
mod sys {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}

#[cfg(feature = "device")]
#[unsafe(no_mangle)]
pub extern "C" fn app_main() {
    device::boot();
}
pub mod art;
pub mod battery;
#[cfg(feature = "device")]
mod device;
pub mod discovery;
pub mod model;
pub mod screen;

#[cfg(all(test, feature = "ui-test", not(feature = "device")))]
#[path = "device/test.rs"]
mod device;
