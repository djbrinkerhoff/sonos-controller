//! LVGL is single-owner. Callbacks enqueue values and the UI timer applies
//! them, including network results. No raw object pointer crosses a task.
use super::*;
use crate::{
    art::{self, Cover},
    battery::{Battery, Source},
    model::{self, Area, Retry, Selection, View},
    sonos::{Favorite, Level, QueueItem, Room, State, Summary, Transport},
};
use artwork::{Job, Target};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
};
use worker::Command;

mod favorites;
mod playing;
mod rooms;
mod settings;
mod widget;
use widget::*;

static INPUT: Mutex<VecDeque<Action>> = Mutex::new(VecDeque::new());
static UPDATES: Mutex<VecDeque<Update>> = Mutex::new(VecDeque::new());
static SELECTION: Mutex<Selection> = Mutex::new(Selection {
    id: String::new(),
    view: View::Now,
});

pub(super) enum Update {
    Rooms(Vec<Room>),
    Areas(Vec<Area>),
    Favorites(Arc<Vec<Favorite>>),
    State(String, Box<State>),
    Queue {
        room: String,
        items: Vec<QueueItem>,
        total: u32,
        track: u32,
    },
    Details(Vec<(String, Summary)>, Vec<(String, Level)>),
    Battery(Battery),
    Art(Job, Cover),
    Connected,
    Select(String),
    Show(View),
    Toast(String, bool),
}
pub(super) fn selection() -> Selection {
    SELECTION.lock().unwrap().clone()
}
pub(super) fn post(update: Update) {
    let mut q = UPDATES.lock().unwrap();
    if q.len() >= 24 {
        if let Some(i) = q
            .iter()
            .position(|v| matches!(v, Update::Art(..) | Update::Toast(..)))
        {
            q.remove(i);
        } else if matches!(update, Update::Art(..)) {
            return;
        } else {
            q.pop_front();
        }
    }
    q.push_back(update);
}
pub(super) fn error(text: &str) {
    log!("{text}");
    post(Update::Toast(text.into(), true));
}
#[derive(Clone, Copy)]
enum Field {
    Ssid,
    Password,
    Seed,
    Area,
}
#[derive(Clone, Copy)]
enum Action {
    Nav(View),
    Empty,
    Previous,
    Toggle,
    Next,
    Mute,
    Slider(Option<usize>),
    Volume(Option<usize>, u8, bool),
    Favorite(usize),
    Refresh,
    Track(u32),
    Room(usize),
    ChooseArea(usize),
    NameArea,
    SaveArea,
    Cancel,
    Edit,
    Digit(char),
    Enter,
    Connect,
    Focus(Field),
    Keyboard,
}
struct Data {
    selection: Selection,
    rooms: Vec<Room>,
    favorites: Arc<Vec<Favorite>>,
    areas: Vec<Area>,
    summaries: BTreeMap<String, Summary>,
    levels: BTreeMap<String, Level>,
    pending: BTreeMap<String, (bool, u64)>,
    state: State,
    position_at: u64,
    battery: Option<Battery>,
    warned: i32,
}
impl Data {
    fn selected(&self) -> Option<&Room> {
        self.rooms.iter().find(|r| r.id == self.selection.id)
    }
    fn in_group(&self, room: &Room) -> bool {
        self.selected()
            .is_some_and(|s| s.coordinator == room.coordinator)
    }
    fn chosen(&self, room: &Room) -> bool {
        self.pending
            .get(&room.id)
            .map(|p| p.0)
            .unwrap_or_else(|| self.in_group(room))
    }
    fn count(&self) -> usize {
        self.rooms.iter().filter(|r| self.in_group(r)).count()
    }
    fn level(&self) -> Level {
        if self.count() > 1 {
            self.state.group
        } else {
            self.state.room
        }
    }
    fn sync(&self) {
        *SELECTION.lock().unwrap() = self.selection.clone();
    }
}

const NAV: [(View, &str, &str); 5] = [
    (View::Now, "\u{f001}", "Playing"),
    (View::Favorites, "\u{f005}", "Favorites"),
    (View::Queue, "\u{f00b}", "Queue"),
    (View::Rooms, "\u{f015}", "Rooms"),
    (View::Settings, "\u{f013}", "Settings"),
];
struct Tab {
    view: View,
    root: Obj,
    button: Obj,
    icon: Obj,
    label: Obj,
}
struct Ui {
    data: Data,
    tabs: Vec<Tab>,
    player: playing::Player,
    rooms: rooms::Rooms,
    queue: playing::Queue,
    favorites: favorites::Grid,
    settings: settings::Settings,
    keyboard: Obj,
    offline: Obj,
    battery: Obj,
    toast: Obj,
    message: Obj,
    toast_until: u64,
    next_second: u64,
}
impl Ui {
    fn new() -> Self {
        let screen = unsafe {
            let display = lv_display_get_default();
            lv_display_set_theme(
                display,
                lv_theme_default_init(display, color(ACCENT), color(MUTED), true, BODY),
            );
            let screen = Obj(lv_screen_active());
            lv_obj_set_style_bg_color(screen.0, color(BG), 0);
            lv_obj_set_style_text_color(screen.0, color(TEXT), 0);
            lv_obj_set_style_text_font(screen.0, BODY, 0);
            lv_obj_remove_flag(screen.0, LV_OBJ_FLAG_SCROLLABLE);
            screen
        };
        let rail = screen.panel(0, 0, 128, 720);
        rail.fill(SURFACE, 0);
        let mut tabs = Vec::new();
        for (index, (view, symbol, title)) in NAV.into_iter().enumerate() {
            let y = if index == 4 { 608 } else { index as i32 * 116 };
            let button = rail
                .button(128, 112, false, Action::Nav(view))
                .rect(0, y, 128, 112);
            button.fill(ACCENT, 0);
            unsafe { lv_obj_set_ext_click_area(button.0, 2) }
            let icon = button.label(symbol, MEDIUM, MUTED);
            icon.align(LV_ALIGN_CENTER, 0, -18);
            let label = button.label(title, CAPTION, MUTED);
            label.align(LV_ALIGN_CENTER, 0, 25);
            let root = screen.panel(128, 96, CONTENT_W, CONTENT_H);
            tabs.push(Tab {
                view,
                root,
                button,
                icon,
                label,
            });
        }
        let offline = screen.label("\u{f071}  Offline", CAPTION, DANGER);
        offline.align(LV_ALIGN_TOP_RIGHT, -221, 34);
        let battery = screen.label("", CAPTION, MUTED);
        battery.align(LV_ALIGN_TOP_RIGHT, -40, 34);
        let player = playing::Player::new(tabs[0].root);
        let favorites = favorites::Grid::new(tabs[1].root);
        let queue = playing::Queue::new(tabs[2].root);
        let rooms = rooms::Rooms::new(tabs[3].root);
        let settings = settings::Settings::new(tabs[4].root);
        let top = Obj(unsafe { lv_layer_top() });
        let keyboard = unsafe {
            let kb = Obj(lv_keyboard_create(top.0)).rect(0, 400, 1280, 320);
            kb.align(LV_ALIGN_BOTTOM_MID, 0, 0);
            lv_obj_set_style_text_font(kb.0, MEDIUM, 0);
            kb.listen(Action::Keyboard);
            kb
        };
        let toast = top.panel(0, 0, 700, 72);
        toast.fill(RAISED, 36);
        toast.align(LV_ALIGN_TOP_MID, 24, 12);
        let message = toast.line(0, 0, 648, "", BODY, TEXT);
        unsafe { lv_obj_set_style_text_align(message.0, LV_TEXT_ALIGN_CENTER, 0) }
        message.align(LV_ALIGN_CENTER, 0, 0);
        toast.hide(true);
        let data = Data {
            selection: Selection::default(),
            rooms: Vec::new(),
            favorites: Arc::default(),
            areas: Vec::new(),
            summaries: BTreeMap::new(),
            levels: BTreeMap::new(),
            pending: BTreeMap::new(),
            state: State::default(),
            position_at: 0,
            battery: None,
            warned: 101,
        };
        let mut ui = Self {
            data,
            tabs,
            player,
            rooms,
            queue,
            favorites,
            settings,
            keyboard,
            offline,
            battery,
            toast,
            message,
            toast_until: 0,
            next_second: 0,
        };
        ui.player.render(&ui.data);
        ui.show(if storage::get("ssid").is_empty() {
            View::Settings
        } else {
            View::Now
        });
        ui
    }
    fn toast(&mut self, text: &str, error: bool) {
        self.message.text(text);
        self.toast.fill(if error { 0x4a2327 } else { RAISED }, 36);
        self.toast.hide(false);
        self.toast_until = now() + if error { 5000 } else { 3500 };
    }
    fn submit(&mut self, c: Command) -> bool {
        if worker::submit(c) {
            return true;
        }
        self.toast("Still working on the last request. Try again.", true);
        false
    }
    fn close_keyboard(&self) {
        unsafe {
            lv_keyboard_set_textarea(self.keyboard.0, ptr::null_mut());
        }
        self.keyboard.hide(true);
        self.settings.move_up(0);
    }
    fn show(&mut self, view: View) {
        self.close_keyboard();
        self.rooms.popup.hide(true);
        self.data.selection.view = view;
        self.data.sync();
        for tab in &self.tabs {
            let active = tab.view == view;
            tab.root.hide(!active);
            unsafe { lv_obj_set_style_bg_opa(tab.button.0, if active { 0x3d } else { 0 }, 0) }
            let ink = if active { ACCENT } else { MUTED };
            tab.icon.tint(ink);
            tab.label.tint(ink);
        }
        match view {
            View::Rooms => {
                self.rooms.render(&self.data);
                worker::poll();
            }
            View::Queue => worker::poll(),
            View::Settings => {
                self.settings.open();
                self.settings.info(self.data.battery);
            }
            View::Now => self.player.render(&self.data),
            View::Favorites => self.favorites.refresh(&self.data),
        }
    }
    fn select(&mut self, id: String) {
        if id != self.data.selection.id {
            self.data.selection.id = id;
            self.data.sync();
            self.data.state = State::default();
            self.player.clear();
            self.queue.clear();
            worker::poll();
        }
        self.player.render(&self.data);
        self.rooms.render(&self.data);
    }
    fn battery(&mut self, b: Battery) {
        self.data.battery = Some(b);
        if self.data.selection.view == View::Settings {
            self.settings.info(Some(b))
        }
        if b.external() {
            self.data.warned = 101;
        }
        let Some(percent) = b.percent else {
            self.battery.text("\u{f287}  Powered");
            self.battery.tint(MUTED);
            return;
        };
        let icon = match percent {
            86.. => '\u{f240}',
            61.. => '\u{f241}',
            36.. => '\u{f242}',
            11.. => '\u{f243}',
            _ => '\u{f244}',
        };
        let plug = if b.external() { "\u{f0e7}  " } else { "" };
        self.battery.text(&format!("{plug}{icon}  {percent}%"));
        self.battery.tint(if !b.external() && percent <= 10 {
            DANGER
        } else {
            MUTED
        });
        if !b.external() {
            for level in [5, 15] {
                if percent <= level && self.data.warned > level {
                    self.data.warned = level;
                    self.toast(
                        &format!("Battery at {percent}%. Plug in the controller."),
                        level == 5,
                    );
                    break;
                }
            }
        }
    }
    fn update(&mut self, msg: Update) {
        match msg {
            Update::Battery(b) => self.battery(b),
            Update::Rooms(list) => {
                self.rooms.reconcile(&self.data.rooms, &list);
                self.data.rooms = list;
                let selected = self
                    .data
                    .selection
                    .room(&self.data.rooms, worker::preferred())
                    .cloned();
                self.data.pending.retain(|id, p| {
                    self.data
                        .rooms
                        .iter()
                        .find(|r| r.id == *id)
                        .is_some_and(|r| {
                            selected
                                .as_ref()
                                .is_some_and(|s| (r.coordinator == s.coordinator) != p.0)
                        })
                });
                self.select(selected.map(|r| r.id).unwrap_or_default());
            }
            Update::Select(id) => self.select(id),
            Update::Favorites(list) => {
                self.data.favorites = list;
                self.favorites.replace(&self.data);
            }
            Update::Areas(areas) => {
                self.data.areas = areas;
                self.rooms.areas(&self.data.areas);
            }
            Update::State(id, state) if id == self.data.selection.id => {
                self.data.position_at = now();
                self.data.state = *state;
                self.data.levels.insert(id, self.data.state.room);
                self.player.render(&self.data);
                if self.data.selection.view == View::Rooms {
                    self.rooms.render(&self.data)
                }
            }
            Update::Details(summaries, levels) => {
                self.data.summaries.extend(summaries);
                self.data.levels.extend(levels);
                if self.data.selection.view == View::Rooms {
                    self.rooms.render(&self.data)
                }
            }
            Update::Art(job, cover) => match job.target {
                Target::Now(ref id)
                    if *id == self.data.selection.id
                        && self.data.state.summary.track.art == job.uri
                        && self.data.selected().is_some_and(|r| r.ip == job.ip) =>
                {
                    self.player.show_cover(cover)
                }
                Target::Tile { index, generation } => self
                    .favorites
                    .accept(&self.data, index, generation, &job.uri, cover),
                _ => {}
            },
            Update::Queue {
                room,
                items,
                total,
                track,
            } if room == self.data.selection.id => self.queue.render(items, total, track),
            Update::Connected => {
                self.settings.open();
                self.toast("Connected", false)
            }
            Update::Toast(text, error) => {
                if error {
                    self.data.pending.clear();
                    self.rooms.render(&self.data);
                }
                self.toast(&text, error);
            }
            Update::Show(view) => self.show(view),
            _ => {}
        }
    }
    fn input(&mut self, a: Action) {
        let id = self.data.selection.id.clone();
        match a {
            Action::Nav(v) => self.show(v),
            Action::Empty => self.show(if id.is_empty() {
                View::Rooms
            } else {
                View::Favorites
            }),
            Action::Previous | Action::Toggle | Action::Next => {
                if id.is_empty() {
                    return;
                }
                let action = match a {
                    Action::Previous => Transport::Previous,
                    Action::Next => Transport::Next,
                    _ => self.data.state.toggle_action(),
                };
                if self.submit(Command::Transport(id, action)) && matches!(a, Action::Toggle) {
                    let playback = &mut self.data.state.summary.playback;
                    *playback = if action == Transport::Play {
                        "PLAYING"
                    } else {
                        "PAUSED_PLAYBACK"
                    }
                    .into();
                    self.player.render(&self.data);
                }
            }
            Action::Mute => {
                let group = self.data.count() > 1;
                let muted = !self.data.level().muted;
                if self.submit(Command::Mute { id, group, muted }) {
                    if group {
                        self.data.state.group.muted = muted
                    }
                    self.data.state.room.muted = muted;
                    for r in &self.data.rooms {
                        if self.data.in_group(r)
                            && let Some(l) = self.data.levels.get_mut(&r.id)
                        {
                            l.muted = muted;
                        }
                    }
                    self.player.volume(&self.data);
                }
            }
            Action::Slider(_) => {}
            Action::Volume(index, value, released) => {
                let group = index.is_none() && self.data.count() > 1;
                if index.is_none() {
                    self.player.volume_text.text(&value.to_string())
                }
                if !released {
                    return;
                }
                let (room, unmute) = if let Some(i) = index {
                    let Some(member) = self.data.rooms.get(i) else {
                        return;
                    };
                    (
                        member.id.clone(),
                        self.data.levels.get(&member.id).is_some_and(|l| l.muted),
                    )
                } else {
                    (id.clone(), self.data.level().muted)
                };
                if self.submit(Command::Volume {
                    id: room.clone(),
                    group,
                    level: value,
                    unmute,
                }) {
                    let level = Level {
                        volume: value,
                        muted: false,
                    };
                    if group {
                        self.data.state.group = level
                    } else {
                        if id == room {
                            self.data.state.room = level
                        }
                        self.data.levels.insert(room, level);
                    }
                    self.player.volume(&self.data);
                    self.rooms.render(&self.data);
                }
            }
            Action::Refresh => {
                self.submit(Command::Refresh);
            }
            Action::Favorite(i) => {
                let Some(f) = self.data.favorites.get(i).cloned() else {
                    return;
                };
                let Some(r) = self.data.selected() else {
                    self.toast("Choose a room first", true);
                    self.show(View::Rooms);
                    return;
                };
                let message = format!("Starting {} in {}", f.title, r.name);
                if self.submit(Command::Favorite(id, f)) {
                    self.toast(&message, false);
                    self.show(View::Now)
                }
            }
            Action::Track(track) => {
                if !id.is_empty() {
                    self.submit(Command::Track(id, track));
                }
            }
            Action::Room(index) => self.room_pressed(index),
            Action::ChooseArea(i) => {
                if let Some(a) = self.data.areas.get(i) {
                    self.submit(Command::Apply(a.clone()));
                }
            }
            Action::NameArea => {
                if id.is_empty() {
                    self.toast("Choose a room first", true);
                    return;
                }
                self.rooms.area_name.set_value("");
                self.rooms.popup.hide(false);
                self.focus(Field::Area);
            }
            Action::SaveArea => {
                let name = self.rooms.area_name.value();
                if name.trim().is_empty() || name.trim().len() > 32 {
                    self.toast("Enter a shorter area name", true);
                    return;
                }
                if self.submit(Command::SaveArea(id, name)) {
                    self.close_keyboard();
                    self.rooms.popup.hide(true)
                }
            }
            Action::Cancel => {
                self.close_keyboard();
                self.rooms.popup.hide(true)
            }
            Action::Focus(field) => self.focus(field),
            Action::Keyboard => self.close_keyboard(),
            Action::Edit => self.settings.edit(),
            Action::Digit(key) => self.settings.digit(key),
            Action::Enter => {
                if !self.settings.unlock() {
                    self.toast("Incorrect passcode", true)
                }
            }
            Action::Connect => {
                let cmd = self.settings.connect();
                self.close_keyboard();
                if self.submit(cmd) {
                    self.toast("Connecting to Wi-Fi...", false)
                }
            }
        }
    }
    fn tick(&mut self) {
        // Consume clicks against the same lists from which they originated.
        let mut input = std::mem::take(&mut *INPUT.lock().unwrap());
        while let Some(a) = input.pop_front() {
            self.input(a)
        }
        let mut updates = std::mem::take(&mut *UPDATES.lock().unwrap());
        while let Some(u) = updates.pop_front() {
            self.update(u)
        }
        let t = now();
        if t >= self.toast_until && self.toast_until != 0 {
            self.toast.hide(true);
            self.toast_until = 0;
        }
        if display::dark() {
            return;
        }
        let view = self.data.selection.view;
        if view == View::Favorites {
            self.favorites.refresh(&self.data)
        }
        if t >= self.next_second {
            self.next_second = t + 1000;
            self.offline.hide(network::online());
            if view == View::Settings {
                self.settings.info(self.data.battery)
            }
            if view == View::Now {
                self.player.progress(&self.data)
            }
            self.player.request(&self.data);
            let count = self.data.pending.len();
            self.data.pending.retain(|_, p| p.1 > t);
            if self.data.pending.len() != count {
                self.rooms.render(&self.data);
            }
        }
    }
}
unsafe extern "C" fn tick(timer: *mut lv_timer_t) {
    // The timer has sole ownership for the life of the LVGL task. Event
    // handlers use INPUT and never take a second reference to the UI.
    unsafe {
        (&mut *lv_timer_get_user_data(timer).cast::<Ui>()).tick();
        lv_timer_set_period(timer, if display::dark() { 250 } else { 16 });
    }
}
pub(super) fn build() -> Result<()> {
    let ui = Box::new(Ui::new());
    let ptr = Box::into_raw(ui);
    if unsafe { lv_timer_create(Some(tick), 16, ptr.cast()) }.is_null() {
        unsafe { drop(Box::from_raw(ptr)) }
        return Err("Cannot start UI timer".into());
    }
    Ok(())
}
#[cfg(all(test, feature = "ui-test", not(feature = "device")))]
mod tests;
