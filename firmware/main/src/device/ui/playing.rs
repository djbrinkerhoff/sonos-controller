use super::*;

pub(super) struct Player {
    full: Obj,
    empty: Obj,
    empty_title: Obj,
    empty_button: Obj,
    title: Obj,
    artist: Obj,
    bar: Obj,
    elapsed: Obj,
    remaining: Obj,
    prev: Obj,
    play: Obj,
    next: Obj,
    mute: Obj,
    volume: Obj,
    pub volume_text: Obj,
    caption: Obj,
    placeholder: Obj,
    image: Obj,
    uri: String,
    retry: Retry,
    // The image object borrows both the descriptor and the pixel allocation.
    cover: Option<(Box<lv_image_dsc_t>, Cover)>,
}
fn clock(s: u32) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}
impl Player {
    pub fn new(root: Obj) -> Self {
        let empty = root.panel(0, 0, CONTENT_W, CONTENT_H);
        let empty_title = empty.label("Nothing playing", TITLE, QUIET);
        empty_title.align(LV_ALIGN_CENTER, 0, -62);
        let empty_button = empty.pill(302, "Browse favorites", false, Action::Empty);
        empty_button.align(LV_ALIGN_CENTER, 0, 55);

        let full = root.panel(0, 0, CONTENT_W, CONTENT_H);
        let placeholder = full.panel(40, 72, 480, 480);
        placeholder.fill(SURFACE, 24);
        placeholder
            .label("\u{f001}", MEDIUM, FAINT)
            .align(LV_ALIGN_CENTER, 0, 0);
        let image = Obj(unsafe { lv_image_create(full.0) }).rect(40, 72, 480, 480);
        image.hide(true);

        let info = full.panel(576, 72, 536, 480);
        let title = info.label("", HEADING, TEXT);
        let artist = info.line(0, 96, 536, "", LARGE, MUTED);
        let bar = Obj(unsafe { lv_bar_create(info.0) }).rect(0, 164, 536, 8);
        bar.fill(RAISED, 4);
        unsafe {
            let line = lv_font_get_line_height(HEADING);
            title.rect(0, 0, 536, 40 + line);
            lv_obj_set_style_text_line_space(title.0, 40 - line, 0);
            lv_label_set_long_mode(title.0, LV_LABEL_LONG_MODE_DOTS);
            lv_obj_set_style_bg_color(bar.0, color(TEXT), LV_PART_INDICATOR);
        }
        let elapsed = info.label("", CAPTION, FAINT);
        elapsed.align(LV_ALIGN_TOP_LEFT, 0, 186);
        let remaining = info.label("", CAPTION, FAINT);
        remaining.align(LV_ALIGN_TOP_RIGHT, 0, 186);
        let prev = info.icon(104, "\u{f048}", false, Action::Previous);
        prev.align(LV_ALIGN_CENTER, -164, 59);
        let play = info.icon(128, "\u{f04b}", true, Action::Toggle);
        play.align(LV_ALIGN_CENTER, 0, 59);
        let next = info.icon(104, "\u{f051}", false, Action::Next);
        next.align(LV_ALIGN_CENTER, 164, 59);
        let mute = info.icon(56, "\u{f028}", false, Action::Mute);
        mute.align(LV_ALIGN_TOP_LEFT, 0, 384);
        let volume = info.slider(372, None);
        volume.align(LV_ALIGN_TOP_LEFT, 80, 384);
        let volume_text = info.label("0", CAPTION, TEXT);
        volume_text.align(LV_ALIGN_TOP_RIGHT, 0, 398);
        let caption = info.line(80, 452, 456, "", CAPTION, FAINT);
        Self {
            full,
            empty,
            empty_title,
            empty_button,
            title,
            artist,
            bar,
            elapsed,
            remaining,
            prev,
            play,
            next,
            mute,
            volume,
            volume_text,
            caption,
            placeholder,
            image,
            uri: String::new(),
            retry: Retry::default(),
            cover: None,
        }
    }
    pub fn clear(&mut self) {
        if let Some((descriptor, _cover)) = self.cover.take() {
            unsafe {
                lv_image_set_src(self.image.0, ptr::null());
                lv_image_cache_drop((&*descriptor as *const lv_image_dsc_t).cast())
            }
        }
        self.image.hide(true);
        self.placeholder.hide(false);
        self.uri.clear();
        self.retry = Retry::default();
    }
    pub fn show_cover(&mut self, cover: Cover) {
        if cover.side != art::NOW || self.cover.is_some() {
            return;
        }
        let side = cover.side as u32;
        let mut d = Box::new(lv_image_dsc_t::default());
        d.header.set_magic(LV_IMAGE_HEADER_MAGIC);
        d.header.set_cf(LV_COLOR_FORMAT_RGB565);
        d.header.set_w(side);
        d.header.set_h(side);
        d.header.set_stride(2 * side);
        d.data = cover.pixels.as_ptr().cast();
        d.data_size = 2 * side * side;
        self.cover = Some((d, cover));
        let descriptor = self.cover.as_ref().unwrap().0.as_ref();
        unsafe { lv_image_set_src(self.image.0, (descriptor as *const lv_image_dsc_t).cast()) }
        self.image.hide(false);
        self.placeholder.hide(true);
    }
    pub fn request(&mut self, data: &Data) {
        let t = now();
        if !self.uri.is_empty()
            && self.cover.is_none()
            && self.retry.ready(t)
            && let Some(room) = data.selected()
            && artwork::request(Target::Now(room.id.clone()), room.ip, &self.uri)
        {
            self.retry.sent(t)
        }
    }
    pub fn volume(&self, data: &Data) {
        let level = data.level();
        self.mute
            .caption()
            .text(if level.muted { "\u{f026}" } else { "\u{f028}" });
        if !self.volume.pressed() {
            self.volume.set_level(level);
            self.volume_text.text(&level.displayed().to_string());
        }
        let count = data.count();
        self.caption.hide(count <= 1);
        if count > 1 {
            self.caption
                .text(&format!("\u{f0c1}  Group volume · {count} rooms"))
        }
    }
    pub fn progress(&self, data: &Data) {
        let progress = model::progress(&data.state, now().saturating_sub(data.position_at));
        for obj in [self.bar, self.elapsed, self.remaining] {
            obj.hide(progress.is_none())
        }
        if let Some((pos, len)) = progress {
            unsafe {
                lv_bar_set_range(self.bar.0, 0, len as i32);
                lv_bar_set_value(self.bar.0, pos as i32, false)
            }
            self.elapsed.text(&clock(pos));
            self.remaining.text(&format!("-{}", clock(len - pos)));
        }
    }
    pub fn render(&mut self, data: &Data) {
        let state = &data.state;
        let track = &state.summary.track;
        if self.uri != track.art {
            self.clear();
            self.uri.clone_from(&track.art);
            self.request(data);
        }
        let empty = track.title.is_empty();
        self.full.hide(empty);
        self.empty.hide(!empty);
        if empty {
            let missing = data.selection.id.is_empty();
            self.empty_title.text(if missing {
                "No room selected"
            } else {
                "Nothing playing"
            });
            self.empty_button.caption().text(if missing {
                "Choose a room"
            } else {
                "Browse favorites"
            });
            return;
        }
        self.title.text(&track.title);
        self.artist.text(&track.artist);
        self.play
            .caption()
            .text(if state.summary.playback == "PLAYING" {
                "\u{f04c}"
            } else {
                "\u{f04b}"
            });
        self.next.disable(!state.supports("Next"));
        self.prev.disable(!state.supports("Previous"));
        self.volume(data);
        self.progress(data);
    }
}

pub(super) struct Queue {
    header: Obj,
    list: Obj,
    rows: Vec<QueueItem>,
    current: u32,
}
impl Queue {
    pub fn new(root: Obj) -> Self {
        let header = root.line(40, 24, 1072, "Up next", MEDIUM, TEXT);
        let list = root.panel(40, 88, 1072, 516);
        list.scroll();
        Self {
            header,
            list,
            rows: Vec::new(),
            current: 0,
        }
    }
    pub fn clear(&mut self) {
        unsafe { lv_obj_clean(self.list.0) }
        self.list.scroll_to(0);
        self.header.text("Up next");
        self.current = 0;
        self.rows.clear();
    }
    pub fn render(&mut self, items: Vec<QueueItem>, total: u32, track: u32) {
        self.header.text(if total == 0 {
            "The queue is empty"
        } else {
            "Up next"
        });
        if total > 0 {
            self.header.text(&format!("Up next · {total} tracks"));
        }
        if total != 0 && self.rows == items && track == self.current {
            return;
        }
        unsafe { lv_obj_clean(self.list.0) }
        if total == 0 {
            self.list.label("Radio and streams play without a queue.\nStart an album or playlist from Favorites.",BODY,MUTED);
        }
        if track != self.current {
            self.list.scroll_to(0)
        }
        self.current = track;
        for (index, item) in items.iter().enumerate() {
            let current = item.number == track;
            let b = self
                .list
                .button(1072, 96, false, Action::Track(item.number));
            b.align(LV_ALIGN_TOP_LEFT, 0, index as i32 * 104);
            b.fill(if current { SURFACE } else { BG }, 16);
            let number = if current {
                "\u{f04b}".into()
            } else {
                item.number.to_string()
            };
            b.line(
                24,
                34,
                72,
                &number,
                CAPTION,
                if current { ACCENT } else { FAINT },
            );
            b.line(
                112,
                14,
                936,
                &item.track.title,
                BODY,
                if current { ACCENT } else { TEXT },
            );
            b.line(112, 55, 936, &item.track.artist, CAPTION, MUTED);
        }
        self.rows = items;
    }
}
