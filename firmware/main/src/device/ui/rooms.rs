use super::*;

const WIDTH: i32 = 524;
const HEIGHT: i32 = 204;
struct Card {
    button: Obj,
    detail: Obj,
    mates: Obj,
    badge: Obj,
    slider: Obj,
}
pub(super) struct Rooms {
    grid: Obj,
    cards: Vec<Card>,
    saved: Obj,
    pub popup: Obj,
    pub area_name: Obj,
}
impl Rooms {
    pub fn new(root: Obj) -> Self {
        root.pill(220, "Save group", false, Action::NameArea)
            .align(LV_ALIGN_TOP_LEFT, 40, 24);
        let saved = root.panel(284, 24, 828, 96);
        saved.scroll();
        unsafe { lv_obj_set_scroll_dir(saved.0, LV_DIR_HOR as _) }
        let grid = root.panel(40, 136, 1072, 464);
        grid.scroll();
        let popup = root.panel(0, 0, CONTENT_W, CONTENT_H);
        popup.fill(BG, 0);
        popup.hide(true);
        unsafe { lv_obj_add_flag(popup.0, LV_OBJ_FLAG_CLICKABLE) }
        popup.line(40, 24, 1000, "Name this group", MEDIUM, TEXT);
        let area_name = popup.field(600, 88, "Group name", "", 32, Field::Area);
        area_name.align(LV_ALIGN_TOP_LEFT, 40, 92);
        popup
            .pill(196, "Save", true, Action::SaveArea)
            .align(LV_ALIGN_TOP_LEFT, 672, 92);
        popup
            .pill(220, "Cancel", false, Action::Cancel)
            .align(LV_ALIGN_TOP_LEFT, 892, 92);
        popup.line(
            40,
            208,
            1072,
            "Reuse a name to replace a saved group.",
            BODY,
            MUTED,
        );
        Self {
            grid,
            cards: Vec::new(),
            saved,
            popup,
            area_name,
        }
    }
    pub fn areas(&self, areas: &[Area]) {
        unsafe { lv_obj_clean(self.saved.0) }
        if areas.is_empty() {
            self.saved
                .label("Tap a room to add or remove it.", BODY, MUTED)
                .align(LV_ALIGN_LEFT_MID, 0, 0);
        }
        for (index, area) in areas.iter().enumerate() {
            let b = self.saved.button(264, 88, false, Action::ChooseArea(index));
            b.align(LV_ALIGN_TOP_LEFT, index as i32 * 280, 0);
            let l = b.line(0, 0, 220, &area.name, BODY, TEXT);
            unsafe { lv_obj_set_style_text_align(l.0, LV_TEXT_ALIGN_CENTER, 0) }
            l.align(LV_ALIGN_CENTER, 0, 0);
        }
    }
    pub fn reconcile(&mut self, old: &[Room], list: &[Room]) {
        // A topology-only change must not delete the control under a finger.
        if old.len() == list.len()
            && old
                .iter()
                .zip(list)
                .all(|(a, b)| a.id == b.id && a.name == b.name)
        {
            return;
        }
        self.cards.clear();
        unsafe { lv_obj_clean(self.grid.0) }
        for (i, room) in list.iter().enumerate() {
            let button = self.grid.button(WIDTH, HEIGHT, false, Action::Room(i));
            button.align(
                LV_ALIGN_TOP_LEFT,
                (i as i32 % 2) * (WIDTH + 24),
                (i as i32 / 2) * (HEIGHT + 24),
            );
            button.fill(SURFACE, 20);
            unsafe { lv_obj_set_style_border_width(button.0, 3, 0) }
            button.line(21, 21, WIDTH - 104, &room.name, MEDIUM, TEXT);
            let detail = button.line(21, 73, WIDTH - 48, "", CAPTION, FAINT);
            let mates = button.line(21, 94, WIDTH - 48, "", CAPTION, MUTED);
            let badge = button.label("\u{f028}", MEDIUM, ACCENT);
            badge.align(LV_ALIGN_TOP_RIGHT, -21, 21);
            let slider = button.slider(WIDTH - 48, Some(i));
            slider.align(LV_ALIGN_BOTTOM_LEFT, 21, -21);
            slider.hide(true);
            self.cards.push(Card {
                button,
                detail,
                mates,
                badge,
                slider,
            });
        }
    }
    pub fn render(&self, data: &Data) {
        for (room, c) in data.rooms.iter().zip(&self.cards) {
            let chosen = data.chosen(room);
            unsafe {
                lv_obj_set_style_border_color(
                    c.button.0,
                    color(if chosen { ACCENT } else { SURFACE }),
                    0,
                )
            }
            let summary = data.summaries.get(&room.coordinator);
            let playing = summary.is_some_and(Summary::playing);
            let detail = match summary.map(|s| &s.track) {
                None => String::new(),
                Some(t) if t.title.is_empty() => "Nothing playing".into(),
                Some(t) if t.artist.is_empty() => t.title.clone(),
                Some(t) => format!("{} · {}", t.title, t.artist),
            };
            c.detail.text(&detail);
            c.detail.tint(if playing { MUTED } else { FAINT });
            c.badge.hide(!playing);
            c.detail.align(
                if chosen {
                    LV_ALIGN_TOP_LEFT
                } else {
                    LV_ALIGN_BOTTOM_LEFT
                },
                21,
                if chosen { 73 } else { -21 },
            );
            let level = data.levels.get(&room.id);
            c.slider.hide(!chosen || level.is_none());
            if let Some(l) = level {
                c.slider.set_level(*l)
            }
            let mates = data
                .rooms
                .iter()
                .filter(|r| r.coordinator == room.coordinator && r.id != room.id)
                .count();
            c.mates.hide(chosen || mates == 0);
            if !chosen && mates > 0 {
                c.mates.text(&format!("\u{f0c1}  with {mates} more"))
            }
        }
    }
}

impl Ui {
    pub(super) fn room_pressed(&mut self, index: usize) {
        let Some(room) = self.data.rooms.get(index) else {
            return;
        };
        let id = room.id.clone();
        let selected = self.data.selection.id.clone();
        if selected.is_empty() {
            self.select(id);
            return;
        }
        let remove = self.data.chosen(room);
        let staying = self
            .data
            .rooms
            .iter()
            .find(|r| r.id != id && self.data.chosen(r))
            .map(|r| r.id.clone());
        if remove && staying.is_none() {
            self.toast("One room stays selected. Tap another room first.", false);
            return;
        }
        let command = if remove {
            Command::Leave(id.clone())
        } else {
            Command::Join {
                member: id.clone(),
                group: selected.clone(),
            }
        };
        if !self.submit(command) {
            return;
        }
        self.data
            .pending
            .insert(id.clone(), (!remove, now() + 10_000));
        if remove
            && id == selected
            && let Some(next) = staying
        {
            self.select(next)
        } else {
            self.rooms.render(&self.data)
        }
    }
}
