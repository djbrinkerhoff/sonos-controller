use super::*;

const CODE: &[u8] = CONFIG_TAB5_SETTINGS_PASSCODE;
const _: () = assert!(
    matches!(
        CODE,
        [b'0'..=b'9', b'0'..=b'9', b'0'..=b'9', b'0'..=b'9', 0]
    ),
    "CONFIG_TAB5_SETTINGS_PASSCODE must contain four digits"
);

pub(super) struct Settings {
    summary: Obj,
    network: Obj,
    passcode: Obj,
    dots: [Obj; 4],
    entered: String,
    form: Obj,
    ssid: Obj,
    password: Obj,
    seed: Obj,
    device: Obj,
}
impl Settings {
    pub fn new(root: Obj) -> Self {
        let summary = root.panel(40, 24, 600, 564);
        summary.line(0, 0, 600, "Wi-Fi", MEDIUM, TEXT);
        summary.line(0, 54, 600, "Network name (2.4 GHz)", CAPTION, MUTED);
        let network = summary.line(0, 96, 600, "", MEDIUM, TEXT);
        summary
            .pill(152, "Edit", false, Action::Edit)
            .align(LV_ALIGN_TOP_LEFT, 0, 167);
        let passcode = root.panel(40, 24, 600, 564);
        passcode.line(0, 0, 380, "Enter passcode", MEDIUM, TEXT);
        let dots = std::array::from_fn(|i| passcode.panel(448 + i as i32 * 36, 10, 20, 20));
        let pad = passcode.panel(0, 52, 600, 376);
        pad.fill(RAISED, 44);
        for (i, c) in "123456789 0<".chars().enumerate() {
            if c == ' ' {
                continue;
            }
            let key = pad.button(194, 89, false, Action::Digit(c));
            key.align(
                LV_ALIGN_TOP_LEFT,
                4 + (i as i32 % 3) * 198,
                4 + (i as i32 / 3) * 93,
            );
            let key_text = if c == '<' {
                "\u{f55a}".into()
            } else {
                c.to_string()
            };
            key.label(&key_text, MEDIUM, TEXT)
                .align(LV_ALIGN_CENTER, 0, 0);
        }
        passcode
            .pill(600, "Enter", true, Action::Enter)
            .align(LV_ALIGN_TOP_LEFT, 0, 440);
        let form = root.panel(40, 24, 600, 564);
        form.line(0, 0, 600, "Wi-Fi", MEDIUM, TEXT);
        let field = |y, label, placeholder, max, field| {
            form.line(0, y, 600, label, CAPTION, MUTED);
            let input = form.field(600, 80, placeholder, "", max, field);
            input.align(LV_ALIGN_TOP_LEFT, 0, y + 32);
            input
        };
        let ssid = field(52, "Network name (2.4 GHz)", "Network", 32, Field::Ssid);
        let password = field(181, "Password", "Password", 63, Field::Password);
        let seed = field(
            310,
            "Speaker IP address (optional)",
            "Found automatically",
            15,
            Field::Seed,
        );
        unsafe {
            lv_textarea_set_password_mode(password.0, true);
            lv_textarea_set_password_show_time(password.0, 0);
            lv_textarea_set_accepted_chars(seed.0, c"0123456789.".as_ptr());
        }
        form.pill(600, "Save", true, Action::Connect)
            .align(LV_ALIGN_TOP_LEFT, 0, 440);
        root.line(672, 24, 440, "This controller", MEDIUM, TEXT);
        let device = root.label("", BODY, MUTED);
        unsafe {
            lv_obj_set_width(device.0, 440);
            lv_obj_set_style_text_line_space(device.0, 10, 0)
        }
        device.align(LV_ALIGN_TOP_LEFT, 672, 82);
        Self {
            summary,
            network,
            passcode,
            dots,
            entered: String::new(),
            form,
            ssid,
            password,
            seed,
            device,
        }
    }
    pub fn move_up(&self, delta: i32) {
        self.form.align(LV_ALIGN_TOP_LEFT, 40, 24 - delta)
    }
    fn render_pin(&self) {
        for (i, dot) in self.dots.iter().enumerate() {
            dot.fill(
                if i < self.entered.len() {
                    ACCENT
                } else {
                    RAISED
                },
                10,
            )
        }
    }
    pub fn open(&mut self) {
        let ssid = storage::get("ssid");
        self.entered.clear();
        self.password.set_value("");
        self.passcode.hide(true);
        self.form.hide(!ssid.is_empty());
        self.summary.hide(ssid.is_empty());
        self.network.text(&ssid);
        if ssid.is_empty() {
            self.edit_network()
        }
    }
    pub fn edit(&mut self) {
        self.entered.clear();
        self.render_pin();
        self.summary.hide(true);
        self.passcode.hide(false);
        self.form.hide(true)
    }
    fn edit_network(&self) {
        self.ssid.set_value(&storage::get("ssid"));
        self.password.set_value(&storage::get("password"));
        self.seed.set_value(&storage::get("seed"));
        self.passcode.hide(true);
        self.form.hide(false);
    }
    pub fn digit(&mut self, key: char) {
        if key == '<' {
            self.entered.pop();
        } else if self.entered.len() < 4 {
            self.entered.push(key)
        }
        self.render_pin();
    }
    pub fn unlock(&mut self) -> bool {
        let valid = self.entered.as_bytes() == &CODE[..4];
        self.entered.clear();
        self.render_pin();
        if valid {
            self.edit_network()
        }
        valid
    }
    pub fn connect(&self) -> Command {
        Command::Connect {
            ssid: self.ssid.value(),
            password: self.password.value(),
            seed: self.seed.value().trim().into(),
        }
    }
    pub fn info(&self, battery: Option<Battery>) {
        let mut s = String::new();
        if let Some(b) = battery {
            let detail = match (b.percent, b.source) {
                (None, _) => "not detected".into(),
                (Some(p), Source::Charging) => {
                    format!("{p}% (charging, {:.1} A)", b.current_ma as f32 / 1000.)
                }
                (Some(p), Source::External) => format!("{p}% (on USB power)"),
                (Some(p), Source::Battery) => format!(
                    "{p}% ({:.2} V, {} mA)",
                    b.pack_mv as f32 / 1000.,
                    -b.current_ma
                ),
            };
            s.push_str(&format!("Battery  {detail}\n"));
        }
        let ip = network::address()
            .map(|a| a.to_string())
            .unwrap_or_else(|| "-".into());
        let (version, slot) = server::firmware();
        let wifi = if network::online() {
            "connected"
        } else {
            "disconnected"
        };
        s.push_str(&format!(
            "Address  {ip}\nFirmware  {version}\nSlot  {slot}\nWi-Fi  {wifi}"
        ));
        self.device.text(&s);
    }
}
impl Ui {
    pub(super) fn focus(&self, field: Field) {
        // Keep the active field above the 320 px software keyboard.
        let (input, delta) = match field {
            Field::Ssid => (self.settings.ssid, 0),
            Field::Password => (self.settings.password, 48),
            Field::Seed => (self.settings.seed, 176),
            Field::Area => (self.rooms.area_name, 0),
        };
        self.settings.move_up(delta);
        unsafe {
            lv_keyboard_set_mode(
                self.keyboard.0,
                if matches!(field, Field::Seed) {
                    LV_KEYBOARD_MODE_NUMBER
                } else {
                    LV_KEYBOARD_MODE_TEXT_LOWER
                },
            );
            lv_keyboard_set_textarea(self.keyboard.0, input.0);
        }
        self.keyboard.hide(false);
    }
}
