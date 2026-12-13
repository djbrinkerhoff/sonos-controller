use super::*;
use crate::screen::{Level, Timeouts};
use std::sync::atomic::AtomicU8;
mod panel;
pub(super) use panel::{power_mode, snapshot, stats};

static LEVEL: AtomicU8 = AtomicU8::new(Level::Awake as u8);
pub(super) fn deep() -> bool {
    LEVEL.load(Ordering::Acquire) == Level::Deep as u8
}
pub(super) fn dark() -> bool {
    LEVEL.load(Ordering::Acquire) >= Level::Off as u8
}
mod touch;
pub(super) use touch::{releases, trace};
static FORCE: AtomicU8 = AtomicU8::new(0);

pub(super) fn force_off(deep: bool) {
    FORCE.store(if deep { 2 } else { 1 }, Ordering::Release)
}

struct Backlight {
    shield: *mut lv_obj_t,
    forced: Option<u64>,
    level: Level,
}
impl Backlight {
    fn set(&mut self, next: Level) {
        let was = self.level;
        if was == next {
            return;
        }
        if was == Level::Deep {
            panel::set_sleep(false);
        }
        let percent = match next {
            Level::Awake => 100,
            Level::Dim => CONFIG_TAB5_DIM_PERCENT,
            _ => 0,
        };
        unsafe {
            bsp_display_brightness_set(percent as i32);
            if next.dark() {
                lv_obj_move_to_index(self.shield, -1);
                lv_obj_remove_flag(self.shield, LV_OBJ_FLAG_HIDDEN);
            } else if was.dark() {
                if !lv_obj_has_state(self.shield, LV_STATE_PRESSED) {
                    lv_obj_add_flag(self.shield, LV_OBJ_FLAG_HIDDEN)
                }
                worker::screen_woke();
            }
        }
        if next == Level::Deep {
            panel::set_sleep(true)
        }
        self.level = next;
        LEVEL.store(next as u8, Ordering::Release);
        log!("Display {next:?}");
    }
    fn tick(&mut self) {
        let can_sleep = power::motion() && !power::external();
        let t = now();
        let force = FORCE.swap(0, Ordering::AcqRel);
        if force > 0 {
            self.forced = Some(t);
            self.set(if force == 2 && can_sleep {
                Level::Deep
            } else {
                Level::Off
            });
            return;
        }
        let moved = power::moved();
        let mut idle = unsafe { lv_display_get_inactive_time(ptr::null()) as u64 };
        if moved > 0 {
            idle = idle.min(t.saturating_sub(moved))
        }
        if let Some(at) = self.forced {
            if idle >= t - at {
                if !can_sleep {
                    self.set(Level::Off)
                }
                return;
            }
            self.forced = None;
        }
        let timeouts = Timeouts {
            dim_sec: CONFIG_TAB5_DIM_SECONDS,
            off_sec: CONFIG_TAB5_OFF_SECONDS,
            deep_min: CONFIG_TAB5_DEEP_OFF_MINUTES,
        };
        self.set(timeouts.level(idle, can_sleep));
    }
}
unsafe extern "C" fn tick(timer: *mut lv_timer_t) {
    // Timer-owned until shutdown, tick never re-enters lv_timer_handler.
    unsafe { (&mut *lv_timer_get_user_data(timer).cast::<Backlight>()).tick() }
}
unsafe extern "C" fn released(e: *mut lv_event_t) {
    unsafe { lv_obj_add_flag(lv_event_get_current_target(e).cast(), LV_OBJ_FLAG_HIDDEN) }
}
fn shield() -> Result<()> {
    unsafe {
        let shield = lv_obj_create(lv_layer_top());
        lv_obj_remove_style_all(shield);
        lv_obj_set_size(shield, 1280, 720);
        lv_obj_add_flag(shield, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_HIDDEN);
        lv_obj_remove_flag(shield, LV_OBJ_FLAG_SCROLLABLE);
        for event in [LV_EVENT_RELEASED, LV_EVENT_PRESS_LOST] {
            lv_obj_add_event_cb(shield, Some(released), event, ptr::null_mut());
        }
        let screen = Backlight {
            shield,
            forced: None,
            level: Level::Awake,
        };
        if lv_timer_create(Some(tick), 250, Box::into_raw(Box::new(screen)).cast()).is_null() {
            return Err("Cannot start screen timer".into());
        }
    }
    Ok(())
}

pub(super) fn locked<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    if !unsafe { bsp_display_lock(2000) } {
        return Err("Display busy".into());
    }
    let result = f();
    unsafe { bsp_display_unlock() }
    result
}

fn scan(bus: i2c_master_bus_handle_t, stage: &str) {
    use std::fmt::Write;
    let mut devices = String::new();
    for addr in 0x08..=0x77 {
        if unsafe { i2c_master_probe(bus, addr, 50) } == 0 {
            let _ = write!(devices, " 0x{addr:02x}");
        }
    }
    log!("SCAN {stage}:{devices}")
}

pub(super) fn start() -> Result<()> {
    let bus = unsafe { bsp_i2c_get_handle() };
    if bus.is_null() {
        return Err("I2C unavailable".into());
    }
    if TAB5_SCAN != 0 {
        scan(bus, "baseline")
    }
    check(
        unsafe { bsp_feature_enable(BSP_FEATURE_LCD, true) },
        "Enable LCD",
    )?;
    if TAB5_SCAN != 0 {
        scan(bus, "LCD enabled");
        check(unsafe { bsp_display_brightness_init() }, "Brightness")?;
        scan(bus, "brightness");
    }
    check(
        unsafe { bsp_feature_enable(BSP_FEATURE_TOUCH, true) },
        "Enable touch",
    )?;
    // The BSP asserts if neither controller answers while coming out of reset.
    if TAB5_SCAN != 0 {
        delay(500);
        scan(bus, "touch enabled");
    } else {
        let mut ready = false;
        for _ in 0..40 {
            if [TAB5_TOUCH_A, TAB5_TOUCH_B]
                .iter()
                .any(|&addr| unsafe { i2c_master_probe(bus, addr as _, 100) == 0 })
            {
                ready = true;
                break;
            }
            delay(50);
        }
        if !ready {
            return Err("Touch controller did not acknowledge reset".into());
        }
    }
    let mut cfg = unsafe { tab5_lvgl_defaults() };
    cfg.task_stack = 16 * 1024;
    check(unsafe { lvgl_port_init(&cfg) }, "Start LVGL")?;
    if TAB5_SCAN != 0 {
        delay(500);
        scan(bus, "LVGL initialized");
        return Ok(());
    }
    locked(|| {
        let input = panel::install()?;
        touch::install(input)?;
        ui::build()?;
        shield()?;
        check(unsafe { bsp_display_backlight_on() }, "Backlight")
    })
}
