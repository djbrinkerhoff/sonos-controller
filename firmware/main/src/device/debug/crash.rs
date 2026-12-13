//! Save the register frame before IDF resets. The panic path must not
//! allocate, lock, format strings or depend on the logging hook.
use super::*;
use std::sync::OnceLock;

const MAGIC: u32 = 0x52535034;
#[derive(Clone, Copy)]
#[repr(C)]
struct Record {
    magic: u32,
    pc: u32,
    ra: u32,
    sp: u32,
    cause: u32,
    value: u32,
    seconds: u32,
    reason: [u8; 64],
    task: [u8; 16],
    reported: u32,
}

#[unsafe(link_section = ".rtc_noinit.tab5_panic")]
static mut SAVED: Record = Record {
    magic: 0,
    pc: 0,
    ra: 0,
    sp: 0,
    cause: 0,
    value: 0,
    seconds: 0,
    reason: [0; 64],
    task: [0; 16],
    reported: 0,
};
static REPORT: OnceLock<String> = OnceLock::new();
unsafe extern "C" {
    fn __real_esp_panic_handler(info: *mut panic_info_t) -> !;
}

#[inline(always)]
unsafe fn copy_message(src: *const std::ffi::c_char, dst: *mut u8, len: usize) {
    for i in 0..len {
        let byte = if src.is_null() || i == len - 1 {
            0
        } else {
            unsafe { *src.add(i) }
        };
        unsafe { dst.add(i).write_volatile(byte) }
        if byte == 0 {
            break;
        }
    }
}

#[unsafe(no_mangle)]
#[unsafe(link_section = ".iram1.tab5_panic")]
unsafe extern "C" fn __wrap_esp_panic_handler(info: *mut panic_info_t) -> ! {
    // IDF has suspended the other core. Write the validity marker last so
    // a nested fault can never expose a partially written frame on reboot.
    unsafe {
        ptr::write_volatile(&raw mut SAVED.magic, 0);
        if !info.is_null() {
            let frame = (*info).frame.cast::<RvExcFrame>();
            if frame.is_null() {
                SAVED.pc = (*info).addr as u32;
                SAVED.ra = 0;
                SAVED.sp = 0;
                SAVED.cause = 0;
                SAVED.value = 0;
            } else {
                SAVED.pc = (*frame).mepc as u32;
                SAVED.ra = (*frame).ra as u32;
                SAVED.sp = (*frame).sp as u32;
                SAVED.cause = (*frame).mcause as u32;
                SAVED.value = (*frame).mtval as u32;
            }
            SAVED.seconds = (esp_timer_get_time() / 1_000_000) as u32;
            copy_message((*info).reason, (&raw mut SAVED.reason).cast(), 64);
            let task = if matches!((*info).core, 0 | 1) {
                xTaskGetCurrentTaskHandleForCore((*info).core)
            } else {
                ptr::null_mut()
            };
            let name = if task.is_null() {
                ptr::null_mut()
            } else {
                pcTaskGetName(task)
            };
            copy_message(name, (&raw mut SAVED.task).cast(), 16);
            SAVED.reported = 0;
            std::sync::atomic::compiler_fence(Ordering::Release);
            ptr::write_volatile(&raw mut SAVED.magic, MAGIC);
        }
        __real_esp_panic_handler(info)
    }
}

fn message(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes.split(|&v| v == 0).next().unwrap_or_default()).into_owned()
}
pub(super) fn init() {
    if matches!(
        unsafe { esp_reset_reason() },
        ESP_RST_POWERON | ESP_RST_BROWNOUT
    ) {
        unsafe { ptr::write_volatile(&raw mut SAVED.magic, 0) }
        return;
    }
    if unsafe { ptr::read_volatile(&raw const SAVED.magic) } != MAGIC {
        return;
    }
    let r = unsafe { ptr::read_volatile(&raw const SAVED) };
    let text = format!(
        "Previous panic after {} s in {}: {}\nPC 0x{:08x} RA 0x{:08x} SP 0x{:08x} cause 0x{:x} mtval 0x{:08x}\n",
        r.seconds,
        message(&r.task),
        message(&r.reason),
        r.pc,
        r.ra,
        r.sp,
        r.cause,
        r.value
    );
    if r.reported == 0 {
        unsafe { ptr::write_volatile(&raw mut SAVED.reported, 1) }
        log!("{text}");
    }
    let _ = REPORT.set(text);
}
pub(super) fn last() -> &'static str {
    REPORT
        .get()
        .map(String::as_str)
        .unwrap_or("No panic recorded since power-on\n")
}
