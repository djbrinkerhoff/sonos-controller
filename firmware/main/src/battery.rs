//! The INA226 measures the two-cell pack. Integrate signed current between
//! samples, anchored when the charger stops. Only a cold start, large drift
//! or a pack swap should make the voltage curve move the count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Battery,
    Charging,
    External,
}
impl Source {
    fn from_current(ma: i32) -> Self {
        if ma > 20 {
            Self::Charging
        } else if ma < -20 {
            Self::Battery
        } else {
            Self::External
        }
    }
}

/// Standby samples the shunt every 200 ms with the radio off. Require a
/// second of external power before waking so one low reading is harmless.
#[derive(Default)]
pub struct StandbyCurrent {
    sum: i64,
    samples: i64,
    external: u8,
}
impl StandbyCurrent {
    pub fn record(&mut self, ma: i32) -> bool {
        self.sum += i64::from(ma);
        self.samples += 1;
        self.external = match Source::from_current(ma) {
            Source::Battery => 0,
            _ => self.external.saturating_add(1),
        };
        self.external >= 5
    }
    pub fn mean(&self) -> i32 {
        self.sum.checked_div(self.samples).unwrap_or(0) as i32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub pack_mv: i32,
    pub current_ma: i32,
    pub source: Source,
    pub percent: Option<i32>,
    pub voltage_percent: i32,
}
impl Battery {
    pub fn external(self) -> bool {
        self.percent.is_none() || self.source != Source::Battery
    }
}

#[derive(Default)]
pub struct Gauge {
    charge: Option<f64>,
    last_ms: Option<u64>,
    shown: Option<i32>,
    seeds: u8,
    far: u8,
}

const CURVE: [(i32, i32); 15] = [
    (3300, 0),
    (3500, 3),
    (3600, 7),
    (3650, 12),
    (3690, 18),
    (3720, 25),
    (3750, 32),
    (3780, 40),
    (3810, 48),
    (3850, 56),
    (3900, 65),
    (3950, 73),
    (4000, 80),
    (4050, 87),
    (4095, 100),
];
fn percent(mv: i32) -> i32 {
    if mv <= CURVE[0].0 {
        return 0;
    }
    for &[(lo, a), (hi, b)] in CURVE.array_windows() {
        if mv <= hi {
            return a + (mv - lo) * (b - a) / (hi - lo);
        }
    }
    100
}
fn resting(mv: i32, ma: i32) -> i32 {
    (mv - ma * 190 / 1000) / 2
}

impl Gauge {
    pub fn restore(&mut self, charge: f64) {
        if (0.0..=100.0).contains(&charge) {
            *self = Self {
                charge: Some(charge),
                seeds: 6,
                ..Default::default()
            };
        }
    }
    pub fn charge(&self) -> Option<f64> {
        self.charge
    }
    pub fn count(&mut self, ma: i32, ms: u64) {
        if let (Some(last), Some(charge)) = (self.last_ms, self.charge) {
            let mah = ma as f64 * ms.saturating_sub(last) as f64 / 3_600_000.0;
            self.charge = Some((charge + mah * 100.0 / 2000.0).clamp(0.0, 100.0));
        }
        self.last_ms = Some(ms);
    }
    pub fn update(&mut self, mv: i32, ma: i32, ms: u64) -> Battery {
        let source = Source::from_current(ma);
        let cell = resting(mv, ma);
        let voltage_percent = percent(cell);
        let mut reading = Battery {
            pack_mv: mv,
            current_ma: ma,
            source,
            percent: None,
            voltage_percent,
        };
        if mv < 5000 {
            *self = Self::default();
            return reading;
        }
        self.count(ma, ms);
        let v = voltage_percent as f64;
        let mut charge = self.charge.unwrap_or(v);
        if source == Source::External && cell >= 4100 {
            charge = 100.0;
            self.seeds = 6;
            self.far = 0;
        } else if self.seeds < 6 {
            // Average the first minute of samples on a cold boot.
            self.seeds += 1;
            charge += (v - charge) / self.seeds as f64;
            self.shown = None;
        } else {
            let gap = v - charge;
            self.far = if gap.abs() > 25.0 { self.far + 1 } else { 0 };
            if self.far >= 3 {
                charge = v;
                self.far = 0;
                self.shown = None;
            } else if gap.abs() > 10.0 {
                charge += 0.02 * (gap - 10.0_f64.copysign(gap));
            }
        }
        self.charge = Some(charge);
        let n = charge.round() as i32;
        let last = self.shown.unwrap_or(n);
        self.shown = Some(match source {
            Source::Charging => last.max(n).min(99),
            Source::Battery => last.min(n),
            Source::External => n,
        });
        reading.percent = self.shown;
        reading
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Feed {
        g: Gauge,
        ms: u64,
    }
    impl Feed {
        fn read(&mut self, mv: i32, ma: i32) -> Battery {
            let b = self.g.update(mv, ma, self.ms);
            self.ms += 10_000;
            b
        }
        fn hold(&mut self, mv: i32, ma: i32, minutes: u32) {
            for _ in 0..minutes * 6 {
                self.read(mv, ma);
            }
        }
        fn shown(&self) -> i32 {
            self.g.shown.unwrap()
        }
    }
    #[test]
    fn curve_and_load_compensation() {
        for (mv, p) in [(3000, 0), (3300, 0), (4150, 100), (4300, 100), (4025, 83)] {
            assert_eq!(percent(mv), p);
        }
        for mv in (3200..=4250).step_by(5) {
            assert!(percent(mv) >= percent(mv - 5))
        }
        assert!(percent(8193 / 2) >= 99);
        assert!(percent(3700) < 30);
        assert!((resting(8058, -231) - resting(8290, 1006)).abs() <= 5);
        let mut f = Feed::default();
        assert_eq!(f.read(8331, 1005).source, Source::Charging);
        assert!((85..=95).contains(&f.shown()));
        assert_eq!(f.read(8058, -231).source, Source::Battery);
        assert_eq!(f.read(8292, -1).source, Source::External);
    }
    #[test]
    fn full_pack_and_unplug_from_device_log() {
        let mut f = Feed::default();
        for ma in [246, 216, 193, 171] {
            assert_eq!(f.read(8377, ma).source, Source::Charging);
            assert_eq!(f.shown(), 99)
        }
        assert_eq!(f.read(8322, -1).source, Source::External);
        assert_eq!(f.shown(), 100);
        f.hold(8292, -1, 30);
        assert_eq!(f.shown(), 100);
        f.read(8210, -228);
        assert_eq!(f.shown(), 100);
        f.hold(8150, -240, 10);
        assert!((97..=99).contains(&f.shown()));
        f.read(8376, 178);
        f.read(8338, -2);
        assert_eq!(f.shown(), 100);
        for mv in (8193..=8338).rev() {
            f.hold(mv, -1, 4);
        }
        assert_eq!(f.shown(), 100);
        f.read(8138, -230);
        assert_eq!(f.shown(), 100);
    }
    #[test]
    fn plugging_in_during_standby() {
        for usb in [-1, 0, 700] {
            let mut current = StandbyCurrent::default();
            assert_eq!(current.mean(), 0);
            for ma in [-39, -38, -40, 0, 1, -1, -3, -40] {
                assert!(!current.record(ma));
            }
            assert_eq!(current.mean(), -20);
            for _ in 0..4 {
                assert!(!current.record(usb));
            }
            assert!(current.record(usb));
        }
    }
    #[test]
    fn standby_and_restart() {
        let mut f = Feed::default();
        f.hold(8292, -1, 1);
        f.hold(8110, -200, 60);
        assert_eq!(f.shown(), 90);
        f.ms += 3 * 3_600_000;
        f.g.count(-54, f.ms);
        f.read(7980, -80);
        assert!((81..=83).contains(&f.shown()));
        f.g.restore(73.4);
        f.read(7760, -200);
        assert_eq!(f.shown(), 73);
    }
    #[test]
    fn drain_noise_swap_and_voltage_drift() {
        let mut f = Feed::default();
        f.hold(7700, -150, 2);
        let start = f.shown();
        for _ in 0..5 {
            for (mv, ma) in [
                (7690, -240),
                (7720, -90),
                (7680, -250),
                (7710, -110),
                (7670, -230),
                (7700, -100),
            ] {
                let before = f.shown();
                f.read(mv, ma);
                assert!(f.shown() <= before);
            }
        }
        assert!(start - f.shown() <= 2);
        assert_eq!(f.read(4200, 0).percent, None);
        assert_eq!(f.g.charge(), None);
        f.hold(7300, -200, 2);
        let low = f.shown();
        f.hold(8250, -200, 1);
        assert!(f.shown() - low >= 40);
        f.hold(8292, -1, 1);
        f.hold(8012, -40, 60);
        assert!((80..=84).contains(&f.read(8012, -40).voltage_percent));
        assert!(f.shown() <= 93);
    }
}
