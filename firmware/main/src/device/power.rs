//! Battery and motion sensors. Lock order during standby is radio, IMU,
//! then battery monitor. Background reads release locks before notifying UI.
use super::*;
use crate::battery::{Battery, Gauge, StandbyCurrent};
use std::sync::{Mutex, atomic::AtomicBool};

const NORMAL: u16 = 0x4727;
const SHUNT_ONLY: u16 = 0x4925;
const CHARGE_MAGIC: u32 = 0x43484731;
static EXTERNAL: AtomicBool = AtomicBool::new(true);
static PAUSED: AtomicBool = AtomicBool::new(false);
static MOTION: AtomicBool = AtomicBool::new(false);
static LAST_MOVE: Mutex<u64> = Mutex::new(0);
static MONITOR: Mutex<Option<Monitor>> = Mutex::new(None);
static IMU: Mutex<Option<Imu>> = Mutex::new(None);

struct Monitor {
    dev: i2c_master_dev_handle_t,
    model: Gauge,
}
struct Imu(*mut bmi270_handle_t);
// These IDF handles have no thread affinity. The corresponding mutex
// serializes every access, including temporary reconfiguration in standby.
unsafe impl Send for Monitor {}
unsafe impl Send for Imu {}

pub(super) fn external() -> bool {
    EXTERNAL.load(Ordering::Acquire)
}
pub(super) fn motion() -> bool {
    MOTION.load(Ordering::Acquire) && !PAUSED.load(Ordering::Acquire)
}
pub(super) fn pause(value: bool) {
    PAUSED.store(value, Ordering::Release)
}
pub(super) fn moved() -> u64 {
    *LAST_MOVE.lock().unwrap()
}
fn note_motion() {
    *LAST_MOVE.lock().unwrap() = now()
}

fn charger() -> Result<()> {
    // Pin 4 cuts power. Only change charger outputs 5/7 and status input 6.
    // Write levels before directions to avoid a glitch on CHG_EN.
    const CHG: u32 = 1 << 7;
    const QC: u32 = 1 << 5;
    unsafe {
        let io = bsp_io_expander1_init();
        if io.is_null() {
            return Err("Charger expander unavailable".into());
        }
        check(
            esp_io_expander_set_output_mode(io, CHG | QC, IO_EXPANDER_OUTPUT_MODE_PUSH_PULL),
            "Charger output mode",
        )?;
        check(esp_io_expander_set_level(io, CHG, 1), "Charger enable")?;
        check(esp_io_expander_set_level(io, QC, 0), "Quick charge")?;
        check(
            esp_io_expander_set_dir(io, CHG | QC, IO_EXPANDER_OUTPUT),
            "Charger outputs",
        )?;
        check(
            esp_io_expander_set_dir(io, 1 << 6, IO_EXPANDER_INPUT),
            "Charge status input",
        )
    }
}
fn device(address: u16) -> Result<i2c_master_dev_handle_t> {
    let config = i2c_device_config_t {
        dev_addr_length: I2C_ADDR_BIT_LEN_7,
        device_address: address,
        scl_speed_hz: 400_000,
        ..Default::default()
    };
    let mut dev = ptr::null_mut();
    unsafe {
        let bus = bsp_i2c_get_handle();
        if bus.is_null() {
            return Err("I2C bus unavailable".into());
        }
        check(
            i2c_master_bus_add_device(bus, &config, &mut dev),
            "I2C registration",
        )?;
    }
    Ok(dev)
}
impl Monitor {
    fn init() -> Result<Self> {
        let mut m = Self {
            dev: device(0x41)?,
            model: Gauge::default(),
        };
        m.configure(NORMAL)?;
        // Ignore uninitialized RTC contents and discard them after power loss.
        let saved = unsafe { ptr::read_volatile(&raw const tab5_charge) };
        if saved.magic == CHARGE_MAGIC
            && !matches!(
                unsafe { esp_reset_reason() },
                ESP_RST_POWERON | ESP_RST_BROWNOUT
            )
        {
            m.model.restore(saved.percent as f64);
        }
        Ok(m)
    }
    fn save(&self) {
        let record = self
            .model
            .charge()
            .map(|n| tab5_charge_t {
                magic: CHARGE_MAGIC,
                percent: n as f32,
            })
            .unwrap_or_default();
        unsafe { ptr::write_volatile(&raw mut tab5_charge, record) }
    }
    fn configure(&self, mode: u16) -> Result<()> {
        let [hi, lo] = mode.to_be_bytes();
        check(
            unsafe { i2c_master_transmit(self.dev, [0, hi, lo].as_ptr(), 3, 100) },
            "INA226 configuration",
        )
    }
    fn read(&self, reg: u8) -> Result<u16> {
        let mut data = [0u8; 2];
        check(
            unsafe { i2c_master_transmit_receive(self.dev, &reg, 1, data.as_mut_ptr(), 2, 100) },
            "INA226 read",
        )?;
        Ok(u16::from_be_bytes(data))
    }
    fn discharge(&self) -> Result<i32> {
        Ok(i32::from(self.read(1)? as i16) / 2)
    }
}
pub(super) fn sample() -> Option<Battery> {
    let mut lock = MONITOR.try_lock().ok()?;
    let m = lock.as_mut()?;
    let (mut mv, mut ma) = (0, 0);
    for n in 0..3 {
        if n != 0 {
            delay(30)
        }
        let (Ok(bus), Ok(discharge)) = (m.read(2), m.discharge()) else {
            EXTERNAL.store(true, Ordering::Release);
            return None;
        };
        mv += i32::from(bus) * 5 / 4;
        ma -= discharge;
    }
    let b = m.model.update(mv / 3, ma / 3, now());
    m.save();
    EXTERNAL.store(b.external(), Ordering::Release);
    Some(b)
}
pub(super) fn measure(seconds: u32) -> Result<String> {
    let lock = MONITOR.lock().unwrap();
    let m = lock.as_ref().ok_or("Battery monitor unavailable")?;
    m.configure(SHUNT_ONLY)?;
    delay(300);
    let end = now() + u64::from(seconds) * 1000;
    let (mut total, mut n, mut low, mut high) = (0, 0, i32::MAX, i32::MIN);
    while now() < end {
        delay(142);
        if let Ok(x) = m.discharge() {
            total += x;
            n += 1;
            low = low.min(x);
            high = high.max(x);
        }
    }
    m.configure(NORMAL)?;
    if n == 0 {
        return Err("No current readings".into());
    }
    Ok(format!(
        "mean {} mA  min {low}  max {high}  over {seconds} s\n",
        total / n
    ))
}
pub(super) fn expanders() -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for address in [0x43, 0x44] {
        let Ok(dev) = device(address) else { continue };
        let _ = write!(out, "0x{address:02x}");
        for reg in [3, 5, 7, 11, 13, 15] {
            let mut byte = 0;
            if unsafe { i2c_master_transmit_receive(dev, &reg, 1, &mut byte, 1, 100) } == 0 {
                let _ = write!(out, " r{reg:02X}={byte:02X}");
            }
        }
        unsafe {
            i2c_master_bus_rm_device(dev);
        }
        out.push('\n');
    }
    out
}
impl Imu {
    fn init() -> Result<Self> {
        let mut driver = bmi270_driver_config_t {
            addr: BMI270_I2C_ADDRESS_L as u8,
            interface: BMI270_USE_I2C,
            ..Default::default()
        };
        driver.__bindgen_anon_1.i2c_bus = unsafe { bsp_i2c_get_handle() };
        let mut handle = ptr::null_mut();
        // Start just after the tick boundary so the driver's reset delay
        // lasts a full tick even on a 100 Hz build.
        for _ in 0..3 {
            unsafe {
                vTaskDelay(1);
            }
            if unsafe { bmi270_create(&driver, &mut handle) } == 0 {
                let config = bmi270_config_t {
                    acce_odr: BMI270_ACC_ODR_50_HZ,
                    acce_range: BMI270_ACC_RANGE_4_G,
                    gyro_odr: BMI270_GYR_ODR_50_HZ,
                    gyro_range: BMI270_GYR_RANGE_500_DPS,
                };
                if unsafe { bmi270_start(handle, &config) } == 0 {
                    return Ok(Self(handle));
                }
                unsafe {
                    bmi270_delete(handle);
                }
            }
            delay(50);
        }
        Err("BMI270 unavailable, keeping touch wake enabled".into())
    }
    fn movement(&self, base: &mut Option<[f32; 3]>, alpha: f32) -> Option<(f32, f32)> {
        let (mut x, mut y, mut z, mut a, mut b, mut c) = (0., 0., 0., 0., 0., 0.);
        unsafe {
            if bmi270_get_acce_data(self.0, &mut x, &mut y, &mut z) != 0
                || bmi270_get_gyro_data(self.0, &mut a, &mut b, &mut c) != 0
            {
                return None;
            }
        }
        let prev = base.get_or_insert([x, y, z]);
        let mut delta = 0.;
        for (v, p) in [x, y, z].into_iter().zip(prev) {
            let d = v - *p;
            delta += d * d;
            *p += d * alpha;
        }
        Some(((a * a + b * b + c * c).sqrt(), delta.sqrt() * 1000.))
    }
}
fn triggered((dps, mg): (f32, f32)) -> bool {
    dps > CONFIG_TAB5_MOTION_DPS as f32 || mg > CONFIG_TAB5_MOTION_MILLI_G as f32
}
extern "C" fn watch(_: *mut c_void) {
    let mut base = None;
    let mut failed = 0;
    let mut maxima = (0.0_f32, 0.0_f32);
    let mut report = now();
    loop {
        delay(40);
        if PAUSED.load(Ordering::Acquire) {
            base = None;
            continue;
        }
        let reading = IMU
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|imu| imu.movement(&mut base, 0.05));
        if let Some(pair) = reading {
            failed = 0;
            MOTION.store(true, Ordering::Release);
            if triggered(pair) && now().saturating_sub(moved()) >= 500 {
                note_motion()
            }
            if TAB5_MOTION_LOG != 0 {
                maxima = (maxima.0.max(pair.0), maxima.1.max(pair.1));
                if now() - report >= 1000 {
                    log!("Motion max: {:.1} dps, {:.0} mg", maxima.0, maxima.1);
                    maxima = (0., 0.);
                    report = now();
                }
            }
        } else {
            failed += 1;
            if failed == 25 {
                MOTION.store(false, Ordering::Release);
                log!("Motion reads failing, retaining touch wake")
            }
        }
    }
}
pub(super) fn init() {
    if let Err(e) = charger() {
        log!("{e}")
    }
    match Monitor::init() {
        Ok(m) => *MONITOR.lock().unwrap() = Some(m),
        Err(e) => log!("{e}"),
    }
    match Imu::init() {
        Ok(imu) => {
            *IMU.lock().unwrap() = Some(imu);
            if let Err(e) = task(c"motion", 6144, 2, watch) {
                log!("{e}")
            }
        }
        Err(e) => log!("{e}"),
    }
}
// Light-sleep in 200 ms steps while the radio is stopped. This runs from
// the command task; it has exclusive use of both sensors for this interval.
pub(super) fn standby(limit_ms: u64) -> Result<&'static str> {
    if !motion() || external() {
        return Err("Standby unavailable".into());
    }
    let result = network::suspended(|| -> Result<&'static str> {
        let imu = IMU.lock().unwrap();
        let imu = imu.as_ref().ok_or("IMU unavailable")?;
        let mut guard = MONITOR.lock().unwrap();
        let m = guard.as_mut().ok_or("Battery monitor unavailable")?;
        let mut base = None;
        imu.movement(&mut base, 0.2).ok_or("IMU read failed")?;
        if !display::deep() || !motion() || external() {
            return Ok("cancelled");
        }
        check(
            unsafe { esp_sleep_enable_timer_wakeup(200_000) },
            "Wake timer",
        )?;
        let touch = unsafe {
            gpio_get_level(TAB5_TOUCH_INT as _) == 1
                && gpio_wakeup_enable(TAB5_TOUCH_INT as _, GPIO_INTR_LOW_LEVEL) == 0
        };
        if touch {
            unsafe {
                esp_sleep_enable_gpio_wakeup();
            }
        }
        let _ = m.configure(SHUNT_ONLY);
        let start = now();
        let mut current = StandbyCurrent::default();
        let reason = loop {
            if unsafe { esp_light_sleep_start() } != 0 {
                break "sleep interrupted";
            }
            if unsafe { esp_sleep_get_wakeup_cause() } == ESP_SLEEP_WAKEUP_GPIO {
                break "touch";
            }
            let Ok(value) = m.discharge() else {
                EXTERNAL.store(true, Ordering::Release);
                break "battery monitor read failed";
            };
            if current.record(-value) {
                EXTERNAL.store(true, Ordering::Release);
                break "external power";
            }
            let Some(reading) = imu.movement(&mut base, 0.2) else {
                break "IMU read failed";
            };
            if triggered(reading) {
                break "motion";
            }
            if !display::deep() || !motion() {
                break "screen wake";
            }
            if limit_ms > 0 && now() - start >= limit_ms {
                break "time limit";
            }
        };
        unsafe {
            esp_sleep_disable_wakeup_source(ESP_SLEEP_WAKEUP_TIMER);
            if touch {
                esp_sleep_disable_wakeup_source(ESP_SLEEP_WAKEUP_GPIO);
                gpio_wakeup_disable(TAB5_TOUCH_INT as _);
            }
        }
        m.configure(NORMAL)?;
        m.model.count(current.mean(), now());
        m.save();
        log!(
            "Standby {} s, woken by {reason}, mean {} mA",
            (now() - start) / 1000,
            current.mean()
        );
        Ok(reason)
    });
    note_motion();
    result?
}
