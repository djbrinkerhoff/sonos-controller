//! The command task exclusively owns the Sonos client. Polls, notifications
//! and wakeups are coalesced separately from the bounded mutation queue.
use super::*;
use crate::{
    battery::Source,
    model::{self, Area, MAX_AREAS, View},
    sonos::{Client, Favorite, Request, Room},
};
use std::{
    collections::VecDeque,
    net::Ipv4Addr,
    sync::{Arc, Mutex, atomic::AtomicBool},
};
use ui::{Update, post};

pub(super) use super::messages::Command;
static QUEUE: Mutex<VecDeque<Command>> = Mutex::new(VecDeque::new());
static SIGNAL: Signal = Signal::new();
static WOKE: AtomicBool = AtomicBool::new(false);
static POLL: AtomicBool = AtomicBool::new(false);

pub(super) fn submit(command: Command) -> bool {
    let mut q = QUEUE.lock().unwrap();
    if q.len() >= 8 {
        return false;
    }
    q.push_back(command);
    drop(q);
    wake();
    true
}
pub(super) fn wake() {
    SIGNAL.notify()
}
pub(super) fn poll() {
    POLL.store(true, Ordering::Release);
    wake()
}
pub(super) fn screen_woke() {
    WOKE.store(true, Ordering::Release);
    wake()
}
fn busy() -> bool {
    !QUEUE.lock().unwrap().is_empty()
}
pub(super) fn preferred() -> &'static str {
    CStr::from_bytes_with_nul(CONFIG_TAB5_DEFAULT_ROOM)
        .unwrap()
        .to_str()
        .unwrap_or_default()
}
pub(super) fn start() -> Result<()> {
    SIGNAL.init()?;
    task(c"sonos", 32 * 1024, 4, run)
}

type SpeakerClient = Client<fn(&Request) -> Result<String>>;
struct Controller {
    client: SpeakerClient,
    seed: Option<Ipv4Addr>,
    catalog: Option<Arc<Vec<Favorite>>>,
    published: Vec<Room>,
    areas: Vec<Area>,
    generation: u32,
    failures: u32,
    rediscover_at: u64,
    connect_at: u64,
    poll_at: u64,
    topology_at: u64,
    summaries_at: u64,
    queue_at: u64,
    queue_for: Option<(String, u32)>,
    catalog_at: u64,
    catalog_due: bool,
    battery_at: u64,
    battery_log_at: u64,
    source: Option<Source>,
    dark: bool,
    quiet_since: Option<u64>,
    playing: bool,
}
impl Controller {
    fn new() -> Self {
        let mut client = SpeakerClient::new(http::soap);
        client.interrupt = busy;
        let areas = (0..MAX_AREAS)
            .filter_map(|i| Area::decode(i, &storage::get(&format!("area{i}"))))
            .collect::<Vec<_>>();
        post(Update::Areas(areas.clone()));
        Self {
            client,
            seed: None,
            catalog: None,
            published: Vec::new(),
            areas,
            generation: 0,
            failures: 0,
            rediscover_at: 0,
            connect_at: 0,
            poll_at: 0,
            topology_at: 0,
            summaries_at: 0,
            queue_at: 0,
            queue_for: None,
            catalog_at: 0,
            catalog_due: false,
            battery_at: 0,
            battery_log_at: 0,
            source: None,
            dark: false,
            quiet_since: None,
            playing: true,
        }
    }
    fn changed(&mut self) {
        self.client.invalidate();
        self.summaries_at = 0;
        self.queue_for = None;
        self.poll_at = 0;
    }
    fn publish(&mut self) {
        let rooms = self.client.topology();
        self.topology_at = now() + 30_000;
        if rooms != self.published {
            let ips = rooms
                .iter()
                .take(32)
                .map(|r| r.ip.to_string())
                .collect::<Vec<_>>()
                .join("\n");
            if !ips.is_empty()
                && storage::get("speakers") != ips
                && let Err(e) = storage::save(&[("speakers", &ips)])
            {
                log!("{e}")
            }
            self.published = rooms.to_vec();
            post(Update::Rooms(self.published.clone()));
            self.queue_for = None;
            self.summaries_at = 0;
        }
    }
    fn catalog(&mut self, seed: Ipv4Addr) -> Result<()> {
        self.catalog_at = now() + 60_000;
        let favorites = self.client.favorites(seed)?;
        if self.catalog.as_deref() != Some(&favorites) {
            let list = Arc::new(favorites);
            post(Update::Favorites(list.clone()));
            self.catalog = Some(list);
        }
        self.catalog_at = now() + 30 * 60_000;
        self.catalog_due = false;
        // Only a complete topology and a complete, playable catalog prove
        // a pending OTA image works on this household's network.
        server::healthy();
        Ok(())
    }
    fn refresh(&mut self) -> Result<()> {
        if !network::online() {
            return Err("Wi-Fi is disconnected".into());
        }
        let generation = network::generation();
        self.connect_at = now() + 30_000;
        self.changed();
        let mut found = None;
        for ip in model::candidates(self.seed, &storage::get("seed"), &storage::get("speakers")) {
            if !network::reachable(ip) {
                continue;
            }
            match self.client.rooms(ip) {
                Ok(_) => {
                    found = Some(ip);
                    break;
                }
                Err(e) => log!("Speaker {ip}: {e}"),
            }
        }
        let seed = if let Some(ip) = found {
            ip
        } else {
            let ip = network::discover()?;
            self.client.rooms(ip)?;
            ip
        };
        if !network::online() || generation != network::generation() {
            self.connect_at = 0;
            return Err("Wi-Fi changed during discovery".into());
        }
        self.seed = Some(seed);
        self.generation = generation;
        self.publish();
        self.catalog_due = true;
        self.catalog(seed)?;
        self.failures = 0;
        Ok(())
    }
    fn connect(&mut self, ssid: String, password: String, seed: String) -> Result<()> {
        let ip = if seed.is_empty() {
            None
        } else {
            Some(
                seed.parse::<Ipv4Addr>()
                    .map_err(|_| "Enter a valid speaker IP address")?,
            )
        };
        network::connect(&ssid, &password)?;
        if (storage::get("ssid") != ssid
            || storage::get("seed") != seed
            || storage::get("password") != password)
            && let Err(e) =
                storage::save(&[("ssid", &ssid), ("password", &password), ("seed", &seed)])
        {
            ui::error(&e.to_string());
        }
        self.seed = ip;
        self.generation = network::generation();
        self.catalog = None;
        self.published.clear();
        post(Update::Connected);
        self.refresh()?;
        post(Update::Show(View::Now));
        Ok(())
    }
    fn topology(&mut self, seed: Ipv4Addr) -> Result<()> {
        if self.client.topology().is_empty() || now() >= self.topology_at {
            self.client.rooms(seed)?;
            self.publish();
        }
        Ok(())
    }
    fn room(&self, id: &str) -> Result<Room> {
        self.client
            .topology()
            .iter()
            .find(|r| r.id == id)
            .cloned()
            .ok_or_else(|| "Room is unavailable".into())
    }
    fn command(&mut self, c: Command) -> Result<()> {
        match c {
            Command::Connect {
                ssid,
                password,
                seed,
            } => return self.connect(ssid, password, seed),
            Command::Refresh => return self.refresh(),
            _ => {}
        }
        if !network::online() {
            return Err("Wi-Fi is disconnected".into());
        }
        let seed = self.seed.ok_or("Connect to a speaker first")?;
        // Commands run before background discovery. Re-resolve room IDs
        // on the new connection even if the old topology has time left.
        let generation = network::generation();
        if self.generation != generation {
            self.changed();
        }
        self.topology(seed)?;
        if !network::online() || generation != network::generation() {
            return Err("Wi-Fi changed while resolving the room".into());
        }
        self.summaries_at = 0;
        match c {
            Command::Connect { .. } | Command::Refresh => unreachable!(),
            Command::Favorite(id, f) => {
                if !self.catalog.as_ref().is_some_and(|list| list.contains(&f)) {
                    return Err("Favorites changed. Pick the favorite again.".into());
                }
                let room = self.room(&id)?;
                if CONFIG_TAB5_START_VOLUME != 0
                    && !preferred().is_empty()
                    && room.name == preferred()
                {
                    let leader = self.client.coordinator(&room)?;
                    let state = self.client.summary(&leader)?;
                    if matches!(
                        state.playback.as_str(),
                        "STOPPED" | "NO_MEDIA_PRESENT" | "PAUSED_PLAYBACK"
                    ) {
                        self.client
                            .volume(&room, CONFIG_TAB5_START_VOLUME as u8, false)?;
                    }
                }
                self.client.play_favorite(&room, &f)?;
                self.queue_for = None;
            }
            Command::Transport(id, action) => self.client.transport(&self.room(&id)?, action)?,
            Command::Volume {
                id,
                group,
                level,
                unmute,
            } => {
                let room = self.room(&id)?;
                // Do not unmute until the new level is committed.
                self.client.volume(&room, level, group)?;
                if unmute {
                    self.client.mute(&room, false, group)?;
                }
            }
            Command::Mute { id, group, muted } => {
                self.client.mute(&self.room(&id)?, muted, group)?
            }
            Command::Join { member, group } => {
                self.client
                    .join(&self.room(&member)?, &self.room(&group)?)?;
                self.changed();
            }
            Command::Leave(id) => {
                self.client.leave(&self.room(&id)?)?;
                self.changed();
            }
            Command::Track(id, number) => {
                self.client.play_track(&self.room(&id)?, number)?;
                self.queue_for = None;
            }
            Command::SaveArea(id, name) => {
                let rooms = self.client.rooms(seed)?;
                let area = Area::create(&name, &id, rooms, &self.areas)?;
                storage::save(&[(&format!("area{}", area.slot), &area.encode())])?;
                self.areas.retain(|old| old.slot != area.slot);
                post(Update::Toast(format!("Saved {}", area.name), false));
                self.areas.push(area);
                self.areas.sort_by_key(|a| a.slot);
                post(Update::Areas(self.areas.clone()));
                self.publish();
            }
            Command::Apply(area) => {
                self.client.apply_area(seed, &area.ids)?;
                self.changed();
                self.topology(seed)?;
                post(Update::Select(area.ids[0].clone()));
                post(Update::Toast(format!("{} is grouped", area.name), false));
            }
        }
        self.failures = 0;
        Ok(())
    }
    fn battery(&mut self) {
        if now() < self.battery_at {
            return;
        }
        self.battery_at = now() + 10_000;
        if let Some(b) = power::sample() {
            if self.source != Some(b.source) || now() >= self.battery_log_at {
                log!("Battery: {b:?}");
                self.battery_log_at = now() + 300_000;
                self.source = Some(b.source);
            }
            post(Update::Battery(b));
        }
    }
    fn room_details(&mut self, room: &Room) {
        self.summaries_at = now() + 15_000;
        let mut summaries = Vec::new();
        let mut levels = Vec::new();
        for r in &self.published {
            if busy() {
                self.summaries_at = 0;
                break;
            }
            if r.coordinator == r.id {
                match self.client.summary(r) {
                    Ok(s) => summaries.push((r.id.clone(), s)),
                    Err(e) => log!("Room {}: {e}", r.name),
                }
            }
            if !busy() && room.coordinator == r.coordinator {
                match self.client.level(r) {
                    Ok(l) => levels.push((r.id.clone(), l)),
                    Err(e) => log!("Volume {}: {e}", r.name),
                }
            }
        }
        post(Update::Details(summaries, levels));
    }
    fn read_state(&mut self) -> Result<()> {
        let seed = self.seed.ok_or("Speaker not found")?;
        self.topology(seed)?;
        let selection = ui::selection();
        let room = selection
            .room(self.client.topology(), preferred())
            .ok_or("No rooms found")?
            .clone();
        let leader = self.client.coordinator(&room)?;
        if self.dark {
            self.playing = true;
            let summary = self.client.summary(&leader)?;
            self.playing = !matches!(
                summary.playback.as_str(),
                "STOPPED" | "PAUSED_PLAYBACK" | "NO_MEDIA_PRESENT"
            );
            return Ok(());
        }
        let state = self.client.state(&room)?;
        self.playing = !matches!(
            state.summary.playback.as_str(),
            "STOPPED" | "PAUSED_PLAYBACK" | "NO_MEDIA_PRESENT"
        );
        self.failures = 0;
        events::select(leader.ip, room.ip);
        let track = state.number;
        post(Update::State(room.id.clone(), Box::new(state)));
        if busy() {
            return Err(Error::Preempted);
        }
        if selection.view == View::Queue
            && (self.queue_for.as_ref() != Some(&(room.id.clone(), track))
                || now() >= self.queue_at)
        {
            let (items, total) = self.client.queue(&room, track.saturating_sub(3), 50)?;
            post(Update::Queue {
                room: room.id.clone(),
                items,
                total,
                track,
            });
            self.queue_for = Some((room.id.clone(), track));
            self.queue_at = now() + 60_000;
        }
        if selection.view == View::Rooms && now() >= self.summaries_at {
            self.room_details(&room)
        }
        if !busy()
            && now() >= self.catalog_at
            && let Err(e) = self.catalog(seed)
        {
            self.catalog_due = true;
            log!("Refreshing favorites: {e}");
        }
        Ok(())
    }
    fn standby(&mut self) -> Result<()> {
        let minutes = u64::from(CONFIG_TAB5_STANDBY_MINUTES);
        if !self.dark || self.playing || minutes == 0 || !network::online() {
            self.quiet_since = None;
            return Ok(());
        }
        let since = *self.quiet_since.get_or_insert_with(now);
        if !display::deep()
            || now() - since < minutes * 60_000
            || power::external()
            || !power::motion()
            || busy()
        {
            return Ok(());
        }
        // Recheck the speaker just before suspending the radio. A missed
        // notification should not interrupt control of active playback.
        self.quiet_since = None;
        self.read_state()?;
        if self.playing || busy() {
            return Ok(());
        }
        let result = power::standby(0);
        self.changed();
        self.battery_at = 0;
        self.playing = true;
        self.generation = 0;
        self.connect_at = 0;
        for _ in 0..150 {
            if network::online() {
                break;
            }
            delay(100)
        }
        result.map(|_| ())
    }
    fn step(&mut self) -> Result<()> {
        self.battery();
        if display::dark() != self.dark {
            self.dark = display::dark();
            network::power_save(self.dark);
            self.poll_at = 0;
        }
        let dirty = events::pending();
        if WOKE.swap(false, Ordering::AcqRel) || dirty & events::TOPOLOGY != 0 {
            self.changed();
        }
        if dirty & events::CONTENT != 0 {
            self.queue_for = None;
            if !self.catalog_due {
                self.catalog_due = true;
                // Periodic check = 30 min after last successful read.
                self.catalog_at = self.catalog_at.saturating_sub(29 * 60_000);
            }
        }
        if POLL.swap(false, Ordering::AcqRel) {
            self.poll_at = 0;
            self.queue_for = None;
            self.summaries_at = 0;
        }
        let command = QUEUE.lock().unwrap().pop_front();
        if let Some(c) = command {
            if let Err(e) = self.command(c) {
                // A timed-out write might already have succeeded. Discard
                // dependent actions, never replay a queue or grouping change.
                if e != Error::Preempted {
                    QUEUE.lock().unwrap().clear();
                }
                return Err(e);
            }
            self.poll_at = 0;
        }
        if busy() || !network::online() {
            return Ok(());
        }
        if self.generation != network::generation() || self.seed.is_none() || self.catalog.is_none()
        {
            if now() < self.connect_at {
                return Ok(());
            }
            self.refresh()?;
        }
        if self.failures >= 5 && now() >= self.rediscover_at {
            self.rediscover_at = now() + 60_000;
            self.refresh()?;
        }
        if dirty != 0 || now() >= self.poll_at {
            self.poll_at = now()
                + if self.dark {
                    300_000
                } else if events::live() {
                    15_000
                } else {
                    4000
                };
            self.read_state()?;
        }
        self.standby()
    }
}
fn init() -> Result<()> {
    check(
        unsafe { bsp_feature_enable(BSP_FEATURE_WIFI, true) },
        "Power Wi-Fi module",
    )?;
    // Powering the C6 resets the charger pins.
    power::init();
    delay(300);
    network::init()?;
    if let Err(e) = server::start() {
        ui::error(&e.to_string())
    }
    if let Err(e) = events::start() {
        ui::error(&e.to_string())
    }
    Ok(())
}
extern "C" fn run(_: *mut c_void) {
    if let Err(e) = init() {
        ui::error(&e.to_string());
        unsafe { vTaskDelete(ptr::null_mut()) }
        return;
    }
    let mut app = Controller::new();
    let ssid = storage::get("ssid");
    if !ssid.is_empty() {
        submit(Command::Connect {
            ssid,
            password: storage::get("password"),
            seed: storage::get("seed"),
        });
    }
    loop {
        match app.step() {
            Ok(()) => {}
            Err(Error::Preempted) => {
                app.poll_at = 0;
            }
            Err(e) => {
                app.changed();
                app.failures = app.failures.saturating_add(1);
                app.poll_at = now() + 4000;
                ui::error(&e.to_string());
            }
        }
        if !busy() {
            let wait = if !network::online() {
                1000
            } else {
                app.poll_at.saturating_sub(now()).clamp(100, 1000) as u32
            };
            SIGNAL.wait(wait);
        }
    }
}
