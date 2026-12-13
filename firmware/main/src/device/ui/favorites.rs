//! A tile is a single LVGL image. The temporary canvas is destroyed after
//! composition, so no canvas keeps a pointer to an evicted draw buffer.
use super::*;
use art::{CACHE_TILES, TILE, TILE_HEIGHT};

const COLS: usize = 5;
const W: i32 = TILE as i32;
const H: i32 = TILE_HEIGHT as i32;
const STEP: i32 = H + 32;
const GAP: i32 = 22;
const _: () = assert!(COLS as i32 * (W + GAP) - GAP <= 1072 && (W + GAP) % 2 == 0);

struct Buffer(*mut lv_draw_buf_t);
impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            lv_image_cache_drop(self.0.cast());
            lv_draw_buf_destroy(self.0)
        }
    }
}
struct Tile {
    image: Obj,
    title: CString,
    pixels: Option<Buffer>,
    has_art: bool,
    retry_at: u64,
}
impl Tile {
    fn evict(&mut self) {
        unsafe { lv_image_set_src(self.image.0, ptr::null()) }
        self.pixels = None;
        self.has_art = false;
        self.retry_at = 0;
    }
    fn compose(&mut self, radio: bool, cover: Option<&Cover>) {
        let Some(buf) = self.pixels.as_ref() else {
            return;
        };
        unsafe {
            // The canvas finishes all draw commands synchronously. Its text
            // and pixel sources remain live through lv_canvas_finish_layer.
            let canvas = lv_canvas_create(lv_layer_top());
            lv_canvas_set_draw_buf(canvas, buf.0);
            lv_canvas_fill_bg(canvas, color(BG), 255);
            let mut layer = lv_layer_t::default();
            lv_canvas_init_layer(canvas, &mut layer);
            let mut rect = lv_draw_rect_dsc_t::default();
            lv_draw_rect_dsc_init(&mut rect);
            let mut icon = lv_draw_label_dsc_t::default();
            lv_draw_label_dsc_init(&mut icon);
            icon.align = LV_TEXT_ALIGN_CENTER;
            icon.text = if radio { c"\u{f519}" } else { c"\u{f001}" }.as_ptr();
            if let Some(cover) = cover {
                let stride = (*buf.0).header.stride() as usize;
                let dest = (*buf.0).data;
                for (y, row) in cover.pixels.chunks_exact(TILE).enumerate() {
                    ptr::copy_nonoverlapping(
                        row.as_ptr().cast::<u8>(),
                        dest.add(y * stride),
                        TILE * 2,
                    );
                }
                self.has_art = true;
            } else {
                rect.bg_color = color(SURFACE);
                rect.radius = 16;
                lv_draw_rect(
                    &mut layer,
                    &rect,
                    &lv_area_t {
                        x1: 0,
                        y1: 0,
                        x2: W - 1,
                        y2: W - 1,
                    },
                );
                icon.font = MEDIUM;
                icon.color = color(FAINT);
                lv_draw_label(
                    &mut layer,
                    &icon,
                    &lv_area_t {
                        x1: 0,
                        y1: W / 2 - 20,
                        x2: W - 1,
                        y2: W / 2 + 20,
                    },
                );
            }
            if radio {
                rect.bg_color = color(BG);
                rect.bg_opa = 204;
                rect.radius = 26;
                let badge = lv_area_t {
                    x1: W - 62,
                    y1: 10,
                    x2: W - 11,
                    y2: 61,
                };
                lv_draw_rect(&mut layer, &rect, &badge);
                icon.font = CAPTION;
                icon.color = color(TEXT);
                lv_draw_label(&mut layer, &icon, &lv_area_t { y1: 23, ..badge });
            }
            let mut title = lv_draw_label_dsc_t::default();
            lv_draw_label_dsc_init(&mut title);
            title.font = BODY;
            title.color = color(TEXT);
            title.line_space = 2;
            title.text = self.title.as_ptr();
            lv_draw_label(
                &mut layer,
                &title,
                &lv_area_t {
                    x1: 0,
                    y1: W + 8,
                    x2: W - 1,
                    y2: H - 1,
                },
            );
            lv_canvas_finish_layer(canvas, &mut layer);
            lv_obj_delete(canvas);
            lv_image_cache_drop(buf.0.cast());
            lv_image_set_src(self.image.0, buf.0.cast());
        }
    }
}
pub(super) struct Grid {
    list: Obj,
    hint: Obj,
    tiles: Vec<Tile>,
    generation: u32,
    range: std::ops::Range<usize>,
    check_at: u64,
}
impl Grid {
    pub fn new(root: Obj) -> Self {
        let hint = root.line(
            40,
            52,
            828,
            "Connect to Wi-Fi in Settings to find your Sonos system.",
            BODY,
            MUTED,
        );
        root.pill(188, "Refresh", false, Action::Refresh)
            .align(LV_ALIGN_TOP_RIGHT, -40, 24);
        let list = root.panel(40, 128, 1072, 456);
        list.scroll();
        Self {
            list,
            hint,
            tiles: Vec::new(),
            generation: 0,
            range: 0..0,
            check_at: 0,
        }
    }
    pub fn replace(&mut self, data: &Data) {
        self.generation = self.generation.wrapping_add(1);
        self.range = 0..0;
        self.check_at = 0;
        // Destroy images before the data their descriptors point to.
        unsafe { lv_obj_clean(self.list.0) }
        self.tiles.clear();
        self.list.scroll_to(0);
        if data.favorites.is_empty() {
            self.hint.text("");
            self.list.label("No Apple Music or Sonos Radio favorites yet.\nAdd some in the Sonos app to see them here.",BODY,MUTED);
            return;
        }
        self.hint
            .text(&format!("{} favorites", data.favorites.len()));
        // The grid is often hidden when a catalog arrives. Measure on a
        // visible layer with the final bounds before LVGL inserts ellipses.
        let measure = Obj(unsafe { lv_layer_top() })
            .label("", BODY, TEXT)
            .rect(0, 0, W, 72);
        unsafe {
            lv_label_set_long_mode(measure.0, LV_LABEL_LONG_MODE_DOTS);
            lv_obj_set_style_text_line_space(measure.0, 2, 0);
            lv_obj_update_layout(measure.0);
        }
        for (i, f) in data.favorites.iter().enumerate() {
            measure.text(&f.title);
            let title = unsafe { CStr::from_ptr(lv_label_get_text(measure.0)).to_owned() };
            let image = Obj(unsafe { lv_image_create(self.list.0) }).rect(
                (i % COLS) as i32 * (W + GAP),
                (i / COLS) as i32 * STEP,
                W,
                H,
            );
            unsafe {
                lv_obj_add_flag(image.0, LV_OBJ_FLAG_CLICKABLE);
                lv_obj_remove_flag(image.0, LV_OBJ_FLAG_SCROLL_ON_FOCUS);
                lv_obj_set_style_outline_color(image.0, color(ACCENT), LV_STATE_PRESSED as _);
                lv_obj_set_style_outline_width(image.0, 3, LV_STATE_PRESSED as _);
                lv_obj_set_style_outline_pad(image.0, 6, LV_STATE_PRESSED as _);
                lv_obj_set_style_radius(image.0, 16, LV_STATE_PRESSED as _);
            }
            image.listen(Action::Favorite(i));
            self.tiles.push(Tile {
                image,
                title,
                pixels: None,
                has_art: false,
                retry_at: 0,
            });
        }
        unsafe { lv_obj_delete(measure.0) }
        if data.selection.view == View::Favorites {
            self.refresh(data)
        }
    }
    pub fn refresh(&mut self, data: &Data) {
        let Some(room) = data.selected() else { return };
        let top = self.list.scroll_y().max(0);
        let start = (top / STEP - 1).max(0) as usize * COLS;
        let end = (((top + 456) / STEP + 3) as usize * COLS).min(self.tiles.len());
        let t = now();
        if start >= end || self.range == (start..end) && t < self.check_at {
            return;
        }
        self.range = start..end;
        self.check_at = t + 1000;
        let mut count = self
            .tiles
            .iter()
            .filter(|tile| tile.pixels.is_some())
            .count();
        for i in self.range.clone() {
            if self.tiles[i].pixels.is_none() {
                if count >= CACHE_TILES {
                    let far = self
                        .tiles
                        .iter()
                        .enumerate()
                        .filter(|(j, tile)| tile.pixels.is_some() && !self.range.contains(j))
                        .max_by_key(|(j, _)| j.abs_diff((start + end) / 2))
                        .map(|(i, _)| i);
                    let Some(j) = far else { continue };
                    self.tiles[j].evict();
                    count -= 1;
                }
                let buf = unsafe {
                    lv_draw_buf_create(TILE as u32, TILE_HEIGHT as u32, LV_COLOR_FORMAT_RGB565, 0)
                };
                if buf.is_null() {
                    break;
                }
                self.tiles[i].pixels = Some(Buffer(buf));
                count += 1;
                self.tiles[i].compose(data.favorites[i].radio, None);
            }
            let tile = &mut self.tiles[i];
            let uri = &data.favorites[i].art;
            if !tile.has_art
                && !uri.is_empty()
                && tile.retry_at <= t
                && artwork::request(
                    Target::Tile {
                        index: i,
                        generation: self.generation,
                    },
                    room.ip,
                    uri,
                )
            {
                tile.retry_at = t + 10_000;
            }
        }
    }
    pub fn accept(&mut self, data: &Data, index: usize, generation: u32, uri: &str, cover: Cover) {
        if generation != self.generation || cover.side != TILE {
            return;
        }
        if let Some(tile) = self.tiles.get_mut(index)
            && let Some(f) = data.favorites.get(index)
            && !tile.has_art
            && uri == f.art
        {
            tile.compose(f.radio, Some(&cover))
        }
    }
}
