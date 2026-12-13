use super::*;
use crate::screen::{Band, HEIGHT, PIXELS, WIDTH};
use crate::sonos::{Provider, Track};
use std::{net::Ipv4Addr, slice};

unsafe extern "C" fn flushed(disp: *mut lv_display_t, area: *const lv_area_t, data: *mut u8) {
    unsafe {
        let a = &*area;
        let screen =
            slice::from_raw_parts_mut(lv_display_get_user_data(disp).cast::<u16>(), PIXELS);
        let band = Band::new(a.x1, a.y1, a.x2, a.y2).unwrap();
        let src = slice::from_raw_parts(data.cast::<u16>(), band.width * band.height);
        band.rotate(src, &mut screen[band.start()..][..band.span()]);
        lv_display_flush_ready(disp);
    }
}
unsafe extern "C" fn read(input: *mut lv_indev_t, data: *mut lv_indev_data_t) {
    unsafe {
        let sample = lv_indev_get_driver_data(input).cast::<lv_indev_data_t>();
        (*data).point = (*sample).point;
        (*data).state = (*sample).state;
    }
}
struct Simulator {
    input: *mut lv_indev_t,
    sample: Box<lv_indev_data_t>,
    pixels: Vec<u16>,
    _draw: Vec<u32>,
}
impl Simulator {
    fn start() -> Self {
        unsafe {
            lv_init();
            // The physical panel and touch sensor are portrait. Use the same
            // two 50-line RGB565 buffers and rotation as the device.
            let disp = lv_display_create(HEIGHT as i32, WIDTH as i32);
            let mut draw = vec![0u32; HEIGHT * 50];
            let mut pixels = vec![0u16; PIXELS];
            lv_display_set_color_format(disp, LV_COLOR_FORMAT_RGB565);
            lv_display_set_buffers(
                disp,
                draw.as_mut_ptr().cast(),
                draw.as_mut_ptr().add(draw.len() / 2).cast(),
                (draw.len() * 2) as u32,
                LV_DISPLAY_RENDER_MODE_PARTIAL,
            );
            lv_display_set_user_data(disp, pixels.as_mut_ptr().cast());
            lv_display_set_flush_cb(disp, Some(flushed));
            lv_display_set_rotation(disp, LV_DISPLAY_ROTATION_90);
            let input = lv_indev_create();
            lv_indev_set_type(input, LV_INDEV_TYPE_POINTER);
            lv_indev_set_mode(input, LV_INDEV_MODE_EVENT);
            lv_indev_set_display(input, disp);
            let mut sample = Box::new(lv_indev_data_t::default());
            lv_indev_set_driver_data(input, ptr::from_mut(&mut *sample).cast());
            lv_indev_set_read_cb(input, Some(read));
            build().unwrap();
            Self {
                input,
                sample,
                pixels,
                _draw: draw,
            }
        }
    }
    fn frame(&mut self) {
        for _ in 0..3 {
            unsafe {
                lv_tick_inc(17);
                lv_timer_handler();
            }
        }
    }
    fn touch(&mut self, x: i32, y: i32, pressed: bool) {
        self.sample.point = lv_point_t {
            x: y,
            y: WIDTH as i32 - 1 - x,
        };
        self.sample.state = if pressed {
            LV_INDEV_STATE_PRESSED
        } else {
            LV_INDEV_STATE_RELEASED
        };
        unsafe { lv_indev_read(self.input) }
        self.frame();
    }
    fn tap(&mut self, x: i32, y: i32) {
        self.touch(x, y, true);
        self.touch(x, y, false)
    }
    fn pixel(&self, x: usize, y: usize) -> u16 {
        self.pixels[(WIDTH - 1 - x) * HEIGHT + y]
    }
    fn light_pixels(&self, x: usize, y: usize, w: usize, h: usize) -> usize {
        (y..y + h)
            .map(|row| {
                (x..x + w)
                    .filter(|&col| self.pixel(col, row) >> 11 > 22)
                    .count()
            })
            .sum()
    }
    fn screen(&self, name: &str) {
        assert!(self.pixels.iter().any(|&px| px != self.pixels[0]));
        if let Ok(dir) = std::env::var("TAB5_RENDER_DIR") {
            let bytes: Vec<_> = (0..PIXELS)
                .flat_map(|i| self.pixel(i % WIDTH, i / WIDTH).to_le_bytes())
                .collect();
            std::fs::write(
                std::path::Path::new(&dir).join(format!("{name}.rgb565")),
                bytes,
            )
            .unwrap();
        }
    }
}
fn state(art: &str) -> State {
    let summary = Summary {
        track: Track {
            title: "Some Kind of Wonderful".into(),
            artist: "The Studio Band".into(),
            album: "Live".into(),
            art: art.into(),
        },
        playback: "PLAYING".into(),
    };
    State {
        summary,
        number: 3,
        actions: "Pause,Next,Previous".into(),
        duration: Some(249),
        position: Some(81),
        room: Level {
            volume: 36,
            muted: false,
        },
        group: Level {
            volume: 29,
            muted: false,
        },
    }
}
fn favorite(i: usize) -> Favorite {
    Favorite {
        id: i.to_string(),
        title: [
            "Piano in the Evening",
            "Classic Radio",
            "An exceptionally long playlist title to test wrapping",
            "New Music Mix",
            "Morning Light",
        ][i % 5]
            .into(),
        art: format!("/cover/{i}"),
        metadata: String::new(),
        uri: format!("uri-{i}"),
        provider: Provider::AppleMusic,
        radio: i % 5 == 1,
    }
}
fn paint(job: Job, value: u16) {
    let side = if matches!(job.target, Target::Now(_)) {
        art::NOW
    } else {
        art::TILE
    };
    post(Update::Art(
        job,
        Cover::prepare(side, side, side == art::TILE, |_, _| value).unwrap(),
    ));
}
#[track_caller]
fn last() -> Command {
    worker::COMMANDS
        .lock()
        .unwrap()
        .pop()
        .expect("Expected a command")
}

fn check_png_decoder() {
    // One opaque red pixel exercises the draw-buffer ABI of LVGL's lodepng.
    const RED: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6,
        0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240,
        31, 0, 5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];
    assert!(png::decode(&RED[..12], true, 4096).is_err());
    assert!(png::decode(&RED[..42], true, 4096).is_err());
    assert!(png::decode(RED, true, 3).is_err());
    for tile in [false, true] {
        let cover = png::decode(RED, tile, 4096).unwrap();
        let side = if tile { art::TILE } else { art::NOW };
        assert_eq!(cover.side, side);
        assert_eq!(cover.pixels[(side / 2) * side + side / 2], 0xf800);
        assert_ne!(cover.pixels[0], 0xf800);
    }
}

// LVGL has one global instance. Drive a single complete session so tests
// running in parallel never share its object graph.
#[test]
fn controller_session() {
    let mut sim = Simulator::start();
    check_png_decoder();
    sim.frame();
    assert_eq!(selection().view, View::Settings);
    sim.screen("setup");
    sim.tap(400, 486);
    sim.screen("keyboard");
    assert!(
        sim.light_pixels(0, 402, 1280, 318) > 1000,
        "numeric keyboard off screen"
    );
    sim.tap(130, 440); // 1
    sim.tap(1020, 520); // Done
    sim.tap(400, 602);
    assert!(matches!(last(),Command::Connect{seed,..} if seed=="1"));
    sim.tap(65, 54);
    assert_eq!(selection().view, View::Now);
    sim.screen("empty");
    *storage::SSID.lock().unwrap() = "Home Network".into();
    let rooms: Vec<_> = ["Dining Room", "Kitchen", "Studio", "Terrace", "Upstairs"]
        .into_iter()
        .enumerate()
        .map(|(i, name)| Room {
            id: format!("room-{i}"),
            ip: Ipv4Addr::new(10, 0, 0, i as u8 + 1),
            name: name.into(),
            coordinator: format!("room-{}", if i == 1 { 2 } else { i }),
        })
        .collect();
    post(Update::Rooms(rooms.clone()));
    post(Update::Battery(Battery {
        pack_mv: 7650,
        current_ma: -236,
        percent: Some(67),
        source: Source::Battery,
        voltage_percent: 65,
    }));
    post(Update::State("room-2".into(), Box::new(state("/old"))));
    sim.frame();
    assert_eq!(selection().id, "room-2");
    let old = artwork::JOBS.lock().unwrap().pop().unwrap();
    post(Update::State("room-2".into(), Box::new(state("/new"))));
    sim.frame();
    let new = artwork::JOBS.lock().unwrap().pop().unwrap();
    paint(old, 0xf800);
    paint(new, 0x2388);
    sim.frame();
    sim.screen("playing");
    assert_eq!(
        sim.pixel(340, 400),
        0x2388,
        "stale cover replaced the current track"
    );
    sim.tap(972, 467);
    assert!(matches!(last(),Command::Transport(id,Transport::Pause) if id=="room-2"));
    sim.tap(732, 580);
    assert!(matches!(
        last(),
        Command::Mute {
            muted: true,
            group: true,
            ..
        }
    ));
    sim.tap(961, 580);
    assert!(matches!(
        last(),
        Command::Volume {
            group: true,
            level: 40..=57,
            unmute: true,
            ..
        }
    ));
    sim.tap(64, 284);
    assert_eq!(selection().view, View::Queue);
    post(Update::Queue {
        room: "room-2".into(),
        items: (1..=12)
            .map(|number| QueueItem {
                number,
                track: state("").summary.track,
            })
            .collect(),
        total: 12,
        track: 3,
    });
    sim.frame();
    sim.screen("queue");
    sim.tap(470, 332);
    assert!(matches!(last(),Command::Track(id,2) if id=="room-2"));
    sim.tap(64, 407);
    assert_eq!(selection().view, View::Rooms);
    post(Update::Details(
        rooms
            .iter()
            .map(|r| (r.id.clone(), state("").summary))
            .collect(),
        rooms
            .iter()
            .map(|r| (r.id.clone(), state("").room))
            .collect(),
    ));
    post(Update::Areas(vec![Area {
        slot: 0,
        name: "Downstairs".into(),
        ids: vec!["room-2".into(), "room-1".into()],
    }]));
    sim.frame();
    sim.screen("rooms");
    sim.tap(270, 310);
    assert!(matches!(last(),Command::Join{member,group} if member=="room-0" && group=="room-2"));
    sim.tap(810, 280);
    assert!(matches!(last(),Command::Leave(id) if id=="room-1"));
    sim.tap(504, 160);
    assert!(matches!(last(), Command::Apply(_)));
    sim.tap(260, 160);
    sim.screen("group");
    sim.tap(230, 523);
    sim.screen("typed"); // a
    sim.tap(890, 234);
    sim.screen("saved");
    assert!(matches!(last(),Command::SaveArea(id,name) if id=="room-2" && name=="a"));
    post(Update::Favorites(Arc::new(
        (0..1000).map(favorite).collect(),
    )));
    sim.tap(64, 172);
    assert_eq!(selection().view, View::Favorites);
    let jobs = std::mem::take(&mut *artwork::JOBS.lock().unwrap());
    assert!(
        (15..=25).contains(&jobs.len()),
        "{} covers requested",
        jobs.len()
    );
    for (i, job) in jobs.into_iter().enumerate() {
        paint(job, [0x5a33, 0xa324, 0x028d, 0x7a90, 0xc4a8][i % 5]);
    }
    sim.frame();
    sim.screen("favorites");
    assert!(
        sim.light_pixels(168, 428, 196, 72) > 250,
        "favorite title was truncated to dots"
    );
    // Visit 50 rows. The first tile should be evicted, then rebuilt. Count
    // image sources to test the actual allocation budget through LVGL.
    unsafe {
        let view = lv_obj_get_child(lv_screen_active(), 2);
        let list = lv_obj_get_child(view, 2);
        assert_eq!(lv_obj_get_child_count(list), 1000);
        let pixels = |i| lv_image_get_src(lv_obj_get_child(list, i));
        for i in 1..=10 {
            lv_obj_scroll_to_y(list, i * 308 * 5, false);
            sim.frame();
            let buffered = (0..1000).filter(|&j| !pixels(j).is_null()).count();
            assert!(buffered <= art::CACHE_TILES);
        }
        assert!(pixels(0).is_null());
        lv_obj_scroll_to_y(list, 0, false);
        sim.frame();
        assert!(!pixels(0).is_null());
    }
    let previous = artwork::JOBS
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|j| matches!(j.target, Target::Tile { index: 0, .. }))
        .unwrap()
        .clone();
    post(Update::Favorites(Arc::new(vec![favorite(0)])));
    paint(previous, 0xf800);
    sim.frame();
    assert_ne!(
        sim.pixel(270, 320),
        0xf800,
        "stale tile after catalog reload"
    );
    sim.tap(270, 320);
    assert!(matches!(last(),Command::Favorite(id,f) if id=="room-2" && f.id=="0"));
    assert_eq!(selection().view, View::Now);
    sim.tap(64, 655);
    assert_eq!(selection().view, View::Settings);
    unsafe { lv_tick_inc(5100) }
    sim.frame();
    sim.screen("settings");
    sim.tap(240, 316);
    sim.screen("pin");
    sim.tap(270, 220);
    sim.tap(400, 602); // Incomplete passcode.
    assert!(worker::COMMANDS.lock().unwrap().is_empty());
    for (x, y) in [(270, 220), (462, 220), (658, 220), (270, 312)] {
        sim.tap(x, y)
    }
    sim.tap(400, 602);
    sim.frame();
    sim.screen("unlocked");
    sim.tap(400, 602);
    assert!(matches!(last(),Command::Connect{ssid,..} if ssid=="Home Network"));
    post(Update::Connected);
    post(Update::Select("room-0".into()));
    sim.frame();
    assert_eq!(selection().id, "room-0");
    assert!(worker::COMMANDS.lock().unwrap().is_empty());
    error("Disconnected");
    post(Update::Show(View::Rooms));
    sim.frame();
    assert_eq!(selection().view, View::Rooms);
    unsafe { lv_deinit() }
}
