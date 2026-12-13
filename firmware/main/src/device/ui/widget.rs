//! Small LVGL building blocks. Handles are confined to this task. The screen
//! owns all widgets. Only grids clear their children and they drop every
//! corresponding handle at the same time.
use super::*;

pub(super) const BG: u32 = art::BG;
pub(super) const SURFACE: u32 = 0x1A1F25;
pub(super) const RAISED: u32 = 0x242B33;
pub(super) const PRESSED: u32 = 0x323B45;
pub(super) const TEXT: u32 = 0xF2F4F6;
pub(super) const QUIET: u32 = 0xB4BBC3;
pub(super) const MUTED: u32 = 0xA3ADB8;
pub(super) const FAINT: u32 = 0x6E7883;
pub(super) const ACCENT: u32 = 0xF5A524;
pub(super) const ON_ACCENT: u32 = 0x1C1405;
pub(super) const DANGER: u32 = 0xFF6B6B;
pub(super) const CONTENT_W: i32 = 1152;
pub(super) const CONTENT_H: i32 = 624;

pub(super) type Font = *const lv_font_t;
pub(super) const TITLE: Font = &raw const font_title_56;
pub(super) const HEADING: Font = &raw const font_title_36;
pub(super) const LARGE: Font = &raw const font_body_36;
pub(super) const MEDIUM: Font = &raw const font_body_32;
pub(super) const BODY: Font = &raw const font_body_26;
pub(super) const CAPTION: Font = &raw const font_caption_22;
pub(super) const ICON: Font = &raw const font_icons_52;

pub(super) fn color(hex: u32) -> lv_color_t {
    unsafe { lv_color_hex(hex) }
}
pub(super) fn label_string(s: &str) -> CString {
    CString::new(s).unwrap_or_default()
}
#[derive(Clone, Copy)]
pub(super) struct Obj(pub(super) *mut lv_obj_t);
impl Obj {
    pub fn rect(self, x: i32, y: i32, w: i32, h: i32) -> Self {
        unsafe {
            lv_obj_set_size(self.0, w, h);
            lv_obj_set_pos(self.0, x, y)
        }
        self
    }
    pub fn align(self, align: lv_align_t, x: i32, y: i32) {
        unsafe { lv_obj_align(self.0, align, x, y) }
    }
    pub fn hide(self, hidden: bool) {
        unsafe { lv_obj_set_flag(self.0, LV_OBJ_FLAG_HIDDEN, hidden) }
    }
    pub fn pressed(self) -> bool {
        unsafe { lv_obj_has_state(self.0, LV_STATE_PRESSED) }
    }
    pub fn disable(self, disabled: bool) {
        unsafe { lv_obj_set_state(self.0, LV_STATE_DISABLED, disabled) }
    }
    pub fn fill(self, bg: u32, radius: i32) {
        unsafe {
            lv_obj_set_style_bg_color(self.0, color(bg), 0);
            lv_obj_set_style_bg_opa(self.0, 255, 0);
            lv_obj_set_style_radius(self.0, radius, 0);
        }
    }
    pub fn panel(self, x: i32, y: i32, w: i32, h: i32) -> Self {
        unsafe {
            let o = lv_obj_create(self.0);
            lv_obj_remove_style_all(o);
            lv_obj_remove_flag(o, LV_OBJ_FLAG_CLICKABLE | LV_OBJ_FLAG_SCROLLABLE);
            Obj(o).rect(x, y, w, h)
        }
    }
    pub fn scroll(self) {
        unsafe {
            lv_obj_add_flag(self.0, LV_OBJ_FLAG_SCROLLABLE | LV_OBJ_FLAG_CLICKABLE);
            lv_obj_set_scroll_dir(self.0, LV_DIR_VER as _);
            lv_obj_set_scrollbar_mode(self.0, LV_SCROLLBAR_MODE_ACTIVE);
        }
    }
    pub fn scroll_y(self) -> i32 {
        unsafe { lv_obj_get_scroll_y(self.0) }
    }
    pub fn scroll_to(self, y: i32) {
        unsafe { lv_obj_scroll_to_y(self.0, y, false) }
    }
    pub fn text(self, value: &str) {
        let s = label_string(value);
        unsafe {
            let current = lv_label_get_text(self.0);
            if current.is_null() || CStr::from_ptr(current) != s.as_c_str() {
                lv_label_set_text(self.0, s.as_ptr())
            }
        }
    }
    pub fn tint(self, hex: u32) {
        unsafe { lv_obj_set_style_text_color(self.0, color(hex), 0) }
    }
    pub fn label(self, value: &str, font: Font, hex: u32) -> Self {
        unsafe {
            let l = Self(lv_label_create(self.0));
            lv_obj_set_style_text_font(l.0, font, 0);
            lv_obj_remove_flag(l.0, LV_OBJ_FLAG_CLICKABLE);
            l.tint(hex);
            l.text(value);
            l
        }
    }
    pub fn line(self, x: i32, y: i32, w: i32, value: &str, font: Font, hex: u32) -> Self {
        unsafe {
            let obj = self
                .label(value, font, hex)
                .rect(x, y, w, lv_font_get_line_height(font));
            lv_label_set_long_mode(obj.0, LV_LABEL_LONG_MODE_DOTS);
            obj
        }
    }
    pub fn button(self, w: i32, h: i32, primary: bool, action: Action) -> Self {
        unsafe {
            let obj = Self(lv_button_create(self.0));
            lv_obj_remove_style_all(obj.0);
            lv_obj_remove_flag(obj.0, LV_OBJ_FLAG_SCROLL_ON_FOCUS | LV_OBJ_FLAG_SCROLLABLE);
            lv_obj_set_size(obj.0, w, h);
            obj.fill(if primary { ACCENT } else { RAISED }, h / 2);
            lv_obj_set_style_bg_color(
                obj.0,
                color(if primary { 0xffc45c } else { PRESSED }),
                LV_STATE_PRESSED as _,
            );
            lv_obj_set_style_opa(obj.0, 102, LV_STATE_DISABLED as _);
            obj.listen(action);
            obj
        }
    }
    pub fn pill(self, w: i32, value: &str, primary: bool, action: Action) -> Self {
        let b = self.button(w, 88, primary, action);
        b.label(value, BODY, if primary { ON_ACCENT } else { TEXT })
            .align(LV_ALIGN_CENTER, 0, 0);
        b
    }
    pub fn icon(self, size: i32, value: &str, primary: bool, action: Action) -> Self {
        let b = self.button(size, size, primary, action);
        let font = if size >= 112 {
            ICON
        } else if size < 88 {
            BODY
        } else {
            MEDIUM
        };
        b.label(value, font, if primary { ON_ACCENT } else { TEXT })
            .align(LV_ALIGN_CENTER, 0, 0);
        if size < 88 {
            unsafe { lv_obj_set_ext_click_area(b.0, (88 - size) / 2) }
        }
        b
    }
    pub fn caption(self) -> Self {
        unsafe { Self(lv_obj_get_child(self.0, 0)) }
    }
    pub fn slider(self, width: i32, index: Option<usize>) -> Self {
        unsafe {
            let obj = Self(lv_slider_create(self.0));
            lv_obj_set_size(obj.0, width, 56);
            lv_slider_set_range(obj.0, 0, 100);
            obj.fill(RAISED, 28);
            lv_obj_set_style_radius(obj.0, 28, LV_PART_INDICATOR);
            lv_obj_set_style_bg_color(obj.0, color(ACCENT), LV_PART_INDICATOR);
            lv_obj_set_style_bg_opa(obj.0, 0, LV_PART_KNOB);
            lv_obj_set_style_pad_left(obj.0, 0, LV_PART_KNOB);
            lv_obj_set_style_pad_right(obj.0, 0, LV_PART_KNOB);
            lv_obj_set_style_pad_top(obj.0, 0, LV_PART_KNOB);
            lv_obj_set_style_pad_bottom(obj.0, 0, LV_PART_KNOB);
            lv_obj_set_style_shadow_width(obj.0, 0, LV_PART_KNOB);
            lv_obj_set_ext_click_area(obj.0, 16);
            lv_obj_remove_flag(obj.0, LV_OBJ_FLAG_EVENT_BUBBLE);
            obj.listen(Action::Slider(index));
            obj
        }
    }
    pub fn set_level(self, level: Level) {
        if !self.pressed() {
            unsafe { lv_slider_set_value(self.0, i32::from(level.displayed()), false) }
        }
    }
    pub fn field(
        self,
        w: i32,
        h: i32,
        placeholder: &str,
        value: &str,
        max: u32,
        field: Field,
    ) -> Self {
        unsafe {
            let input = Self(lv_textarea_create(self.0));
            lv_textarea_set_one_line(input.0, true);
            lv_textarea_set_max_length(input.0, max);
            lv_textarea_set_placeholder_text(input.0, label_string(placeholder).as_ptr());
            lv_textarea_set_text(input.0, label_string(value).as_ptr());
            lv_obj_set_style_text_font(input.0, BODY, 0);
            lv_obj_set_size(input.0, w, h);
            input.listen(Action::Focus(field));
            input
        }
    }
    pub fn value(self) -> String {
        unsafe {
            CStr::from_ptr(lv_textarea_get_text(self.0))
                .to_string_lossy()
                .into_owned()
        }
    }
    pub fn set_value(self, s: &str) {
        unsafe { lv_textarea_set_text(self.0, label_string(s).as_ptr()) }
    }
    pub fn listen(self, action: Action) {
        unsafe {
            let data = Box::into_raw(Box::new(action));
            if lv_obj_add_event_cb(self.0, Some(input_event), LV_EVENT_ALL, data.cast()).is_null() {
                drop(Box::from_raw(data))
            }
        }
    }
}

// Only copy values out of input callbacks. The timer can then safely rebuild
// a list without deleting a widget out from under the event dispatcher.
unsafe extern "C" fn input_event(e: *mut lv_event_t) {
    unsafe {
        if lv_event_get_target(e) != lv_event_get_current_target(e) {
            return;
        }
        let data = lv_event_get_user_data(e).cast::<Action>();
        let code = lv_event_get_code(e);
        if code == LV_EVENT_DELETE {
            drop(Box::from_raw(data));
            return;
        }
        let action = match *data {
            Action::Slider(index) if matches!(code, LV_EVENT_RELEASED | LV_EVENT_VALUE_CHANGED) => {
                let value = lv_slider_get_value(lv_event_get_target(e).cast()).clamp(0, 100) as u8;
                Action::Volume(index, value, code == LV_EVENT_RELEASED)
            }
            Action::Slider(_) => return,
            Action::Keyboard if matches!(code, LV_EVENT_READY | LV_EVENT_CANCEL) => {
                Action::Keyboard
            }
            Action::Keyboard => return,
            action if code == LV_EVENT_CLICKED => action,
            _ => return,
        };
        let mut q = INPUT.lock().unwrap();
        if let Action::Volume(index, _, false) = action
            && matches!(q.back(),Some(Action::Volume(i,_,false)) if *i==index)
        {
            q.pop_back();
        }
        if q.len() < 32 {
            q.push_back(action);
        }
    }
}
