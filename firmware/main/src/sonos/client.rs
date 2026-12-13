use super::*;
use xml::{Fields, FieldsExt};

const AV: &str = "AVTransport";
const ROOM: &str = "RenderingControl";
const GROUP: &str = "GroupRenderingControl";
const INSTANCE: (&str, &str) = ("InstanceID", "0");
const CHANNEL: (&str, &str) = ("Channel", "Master");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Play,
    Pause,
    Stop,
    Previous,
    Next,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub ip: Ipv4Addr,
    pub path: String,
    pub service: String,
    pub action: &'static str,
    pub body: String,
}

pub struct Client<T> {
    send: T,
    services: Services,
    rooms: Vec<Room>,
    pub interrupt: fn() -> bool,
}

impl<T: FnMut(&Request) -> Result<String>> Client<T> {
    pub fn new(send: T) -> Self {
        Self {
            send,
            services: Services::new(),
            rooms: vec![],
            interrupt: || false,
        }
    }
    fn yield_read(&self) -> Result<()> {
        if (self.interrupt)() {
            Err(Error::Preempted)
        } else {
            Ok(())
        }
    }
    fn call(
        &mut self,
        ip: Ipv4Addr,
        service: &str,
        action: &'static str,
        args: &[(&str, &str)],
    ) -> Result<Fields> {
        let prefix = match service {
            AV | ROOM | GROUP => "/MediaRenderer",
            "ContentDirectory" => "/MediaServer",
            _ => "",
        };
        let schema = match service {
            "ZoneGroupTopology" | "MusicServices" => "schemas-rinconnetworks-com",
            _ => "schemas-upnp-org",
        };
        let path = format!("{prefix}/{service}/Control");
        let service = format!("urn:{schema}:service:{service}:1");
        // Argument order is significant on Sonos. Each call passes an ordered slice.
        let body = xml::envelope(&service, action, args);
        let reply = (self.send)(&Request {
            ip,
            service,
            path,
            action,
            body,
        })?;
        xml::response(&reply)
    }
    pub fn invalidate(&mut self) {
        self.rooms.clear()
    }
    pub fn topology(&self) -> &[Room] {
        &self.rooms
    }
    pub fn rooms(&mut self, ip: Ipv4Addr) -> Result<&[Room]> {
        let fields = self.call(ip, "ZoneGroupTopology", "GetZoneGroupState", &[])?;
        let rooms = xml::rooms(fields.required("ZoneGroupState")?)?;
        if rooms.is_empty() {
            return Err("No usable rooms in speaker topology".into());
        }
        self.rooms = rooms;
        Ok(&self.rooms)
    }
    pub fn coordinator(&mut self, room: &Room) -> Result<Room> {
        if !self.rooms.iter().any(|r| r.id == room.id) {
            self.rooms(room.ip)?;
        }
        let fresh = self
            .rooms
            .iter()
            .find(|r| r.id == room.id)
            .ok_or("Room is no longer available")?;
        self.rooms
            .iter()
            .find(|r| r.id == fresh.coordinator)
            .cloned()
            .ok_or_else(|| "Group coordinator is unavailable".into())
    }
    fn browse(
        &mut self,
        ip: Ipv4Addr,
        object: &str,
        filter: &str,
        start: u32,
        count: u32,
    ) -> Result<Fields> {
        self.call(
            ip,
            "ContentDirectory",
            "Browse",
            &[
                ("ObjectID", object),
                ("BrowseFlag", "BrowseDirectChildren"),
                ("Filter", filter),
                ("StartingIndex", &start.to_string()),
                ("RequestedCount", &count.to_string()),
                ("SortCriteria", ""),
            ],
        )
    }
    pub fn favorites(&mut self, ip: Ipv4Addr) -> Result<Vec<Favorite>> {
        let services = xml::services(
            self.call(ip, "MusicServices", "ListAvailableServices", &[])?
                .required("AvailableServiceDescriptorList")?,
        )?;
        let mut list = Vec::new();
        let mut snapshot = None;
        let mut start = 0;
        loop {
            if start > 0 {
                self.yield_read()?;
            }
            let fields = self.browse(ip, "FV:2", "*", start, 64)?;
            let revision = fields.required("UpdateID")?;
            let n = fields.num("NumberReturned")?;
            let total = fields.num("TotalMatches")?;
            let first = snapshot.get_or_insert_with(|| (revision.to_owned(), total));
            if revision.is_empty() || first.0 != revision || first.1 != total {
                return Err("Favorites changed. Refresh again.".into());
            }
            if total > 1000 {
                return Err("Favorites exceed the 1000-item device limit".into());
            }
            if n > 64 || start + n > total || n == 0 && start < total {
                return Err("Incomplete favorites response".into());
            }
            let page = xml::favorites(fields.required("Result")?, &services, n)?;
            list.extend(page);
            start += n;
            if start >= total {
                // The service list and playable favorites are a single snapshot.
                self.services = services;
                return Ok(list);
            }
        }
    }
    pub fn queue(&mut self, room: &Room, start: u32, count: u32) -> Result<(Vec<QueueItem>, u32)> {
        if count == 0 || start > i32::MAX as u32 {
            return Err("Invalid queue range".into());
        }
        let target = self.coordinator(room)?;
        let fields = self.browse(
            target.ip,
            "Q:0",
            "dc:title,res,dc:creator,upnp:artist,upnp:album,upnp:albumArtURI",
            start,
            count.min(100),
        )?;
        let page = xml::queue(fields.required("Result")?, start)?;
        let total = fields.num("TotalMatches")?;
        let n = fields.num("NumberReturned")?;
        if n > count.min(100) || n as usize != page.len() || n > total.saturating_sub(start) {
            return Err("Inconsistent queue response".into());
        }
        Ok((page, total))
    }
    fn position(&mut self, ip: Ipv4Addr, interruptible: bool) -> Result<(Summary, Fields)> {
        let fields = self.call(ip, AV, "GetPositionInfo", &[INSTANCE])?;
        if interruptible {
            self.yield_read()?;
        }
        let t = self.call(ip, AV, "GetTransportInfo", &[INSTANCE])?;
        let summary = Summary {
            track: xml::metadata(&fields)?,
            playback: t.value("CurrentTransportState").into(),
        };
        Ok((summary, fields))
    }
    pub fn summary(&mut self, leader: &Room) -> Result<Summary> {
        Ok(self.position(leader.ip, false)?.0)
    }
    fn read_level(&mut self, ip: Ipv4Addr, group: bool, interruptible: bool) -> Result<Level> {
        let (service, vol, mute, args): (_, _, _, &[_]) = if group {
            (GROUP, "GetGroupVolume", "GetGroupMute", &[INSTANCE])
        } else {
            (ROOM, "GetVolume", "GetMute", &[INSTANCE, CHANNEL])
        };
        let v = self.call(ip, service, vol, args)?.num("CurrentVolume")?;
        if v > 100 {
            return Err("Volume is out of range".into());
        }
        if interruptible {
            self.yield_read()?;
        }
        let m = self.call(ip, service, mute, args)?;
        Ok(Level {
            volume: v as u8,
            muted: m.value("CurrentMute") == "1",
        })
    }
    pub fn level(&mut self, room: &Room) -> Result<Level> {
        self.read_level(room.ip, false, false)
    }
    pub fn state(&mut self, room: &Room) -> Result<State> {
        let leader = self.coordinator(room)?;
        let (summary, p) = self.position(leader.ip, true)?;
        self.yield_read()?;
        let actions = self
            .call(leader.ip, AV, "GetCurrentTransportActions", &[INSTANCE])?
            .value("Actions")
            .into();
        self.yield_read()?;
        let own = self.read_level(room.ip, false, true)?;
        self.yield_read()?;
        let group = self.read_level(leader.ip, true, true)?;
        let duration = clock(p.value("TrackDuration")).filter(|n| *n > 0);
        Ok(State {
            summary,
            actions,
            room: own,
            group,
            number: p.num("Track").unwrap_or(0),
            duration,
            position: duration.and_then(|_| clock(p.value("RelTime"))),
        })
    }
    fn set_uri(&mut self, ip: Ipv4Addr, uri: &str, metadata: &str) -> Result<()> {
        self.call(
            ip,
            AV,
            "SetAVTransportURI",
            &[
                INSTANCE,
                ("CurrentURI", uri),
                ("CurrentURIMetaData", metadata),
            ],
        )?;
        Ok(())
    }
    fn seek(&mut self, ip: Ipv4Addr, track: u32) -> Result<()> {
        self.call(
            ip,
            AV,
            "Seek",
            &[
                INSTANCE,
                ("Unit", "TRACK_NR"),
                ("Target", &track.to_string()),
            ],
        )?;
        Ok(())
    }
    fn play(&mut self, ip: Ipv4Addr) -> Result<()> {
        self.call(ip, AV, "Play", &[INSTANCE, ("Speed", "1")])?;
        Ok(())
    }
    pub fn play_favorite(&mut self, room: &Room, f: &Favorite) -> Result<()> {
        let (provider, radio) = xml::classify(&f.uri, &f.metadata, &self.services)?;
        if provider != f.provider || radio != f.radio {
            return Err("Favorite changed; refresh again".into());
        }
        let target = self.coordinator(room)?;
        if radio {
            self.set_uri(target.ip, &f.uri, &f.metadata)?;
        } else {
            self.call(target.ip, AV, "RemoveAllTracksFromQueue", &[INSTANCE])?;
            let first = self
                .call(
                    target.ip,
                    AV,
                    "AddURIToQueue",
                    &[
                        INSTANCE,
                        ("EnqueuedURI", &f.uri),
                        ("EnqueuedURIMetaData", &f.metadata),
                        ("DesiredFirstTrackNumberEnqueued", "0"),
                        ("EnqueueAsNext", "0"),
                    ],
                )?
                .num("FirstTrackNumberEnqueued")?;
            if first == 0 {
                return Err("No track was added".into());
            }
            self.set_uri(target.ip, &format!("x-rincon-queue:{}#0", target.id), "")?;
            self.seek(target.ip, first)?;
        }
        self.play(target.ip)
    }
    pub fn play_track(&mut self, room: &Room, number: u32) -> Result<()> {
        if number == 0 {
            return Err("Invalid queue track number".into());
        }
        let target = self.coordinator(room)?;
        let uri = format!("x-rincon-queue:{}#0", target.id);
        if self
            .call(target.ip, AV, "GetMediaInfo", &[INSTANCE])?
            .value("CurrentURI")
            != uri
        {
            self.set_uri(target.ip, &uri, "")?;
        }
        self.seek(target.ip, number)?;
        self.play(target.ip)
    }
    pub fn transport(&mut self, room: &Room, action: Transport) -> Result<()> {
        let ip = self.coordinator(room)?.ip;
        let verb = match action {
            Transport::Play => return self.play(ip),
            Transport::Pause => "Pause",
            Transport::Stop => "Stop",
            Transport::Next => "Next",
            Transport::Previous => "Previous",
        };
        self.call(ip, AV, verb, &[INSTANCE])?;
        Ok(())
    }
    pub fn volume(&mut self, room: &Room, value: u8, group: bool) -> Result<()> {
        if value > 100 {
            return Err("Volume must be 0 to 100".into());
        }
        let value = value.to_string();
        if group {
            let ip = self.coordinator(room)?.ip;
            self.call(ip, GROUP, "SnapshotGroupVolume", &[INSTANCE])?;
            self.call(
                ip,
                GROUP,
                "SetGroupVolume",
                &[INSTANCE, ("DesiredVolume", &value)],
            )?;
        } else {
            self.call(
                room.ip,
                ROOM,
                "SetVolume",
                &[INSTANCE, CHANNEL, ("DesiredVolume", &value)],
            )?;
        }
        Ok(())
    }
    pub fn mute(&mut self, room: &Room, value: bool, group: bool) -> Result<()> {
        let field = ("DesiredMute", if value { "1" } else { "0" });
        if group {
            let ip = self.coordinator(room)?.ip;
            self.call(ip, GROUP, "SetGroupMute", &[INSTANCE, field])?;
        } else {
            self.call(room.ip, ROOM, "SetMute", &[INSTANCE, CHANNEL, field])?;
        }
        Ok(())
    }
    pub fn join(&mut self, room: &Room, destination: &Room) -> Result<()> {
        let target = self.coordinator(destination)?;
        self.join_coordinator(room, &target)
    }
    fn join_coordinator(&mut self, room: &Room, target: &Room) -> Result<()> {
        if room.id == target.id {
            return Ok(());
        }
        self.invalidate();
        self.set_uri(room.ip, &format!("x-rincon:{}", target.id), "")
    }
    fn ungroup(&mut self, room: &Room) -> Result<()> {
        self.invalidate();
        self.call(
            room.ip,
            AV,
            "BecomeCoordinatorOfStandaloneGroup",
            &[INSTANCE],
        )?;
        Ok(())
    }
    pub fn leave(&mut self, room: &Room) -> Result<()> {
        let all = self.rooms(room.ip)?;
        let selected = all
            .iter()
            .find(|r| r.id == room.id)
            .cloned()
            .ok_or("Room is no longer available")?;
        let Some(heir) = all
            .iter()
            .find(|r| r.id != selected.id && r.coordinator == selected.coordinator)
        else {
            return Ok(());
        };
        if selected.coordinator == selected.id {
            let next = heir.id.clone();
            self.invalidate();
            match self.call(
                selected.ip,
                AV,
                "DelegateGroupCoordinationTo",
                &[INSTANCE, ("NewCoordinator", &next), ("RejoinGroup", "0")],
            ) {
                // Older firmware can reject delegation. A transport failure is
                // ambiguous and must never trigger a second mutating command.
                Err(Error::Fault(_)) => {}
                result => return result.map(|_| ()),
            }
        }
        self.ungroup(&selected)
    }
    pub fn apply_area(&mut self, ip: Ipv4Addr, ids: &[String]) -> Result<()> {
        if ids.is_empty() || ids.len() > 32 {
            return Err("Invalid saved area".into());
        }
        let all = self.rooms(ip)?;
        let mut wanted = Vec::<Room>::new();
        for id in ids {
            if wanted.iter().any(|r| r.id == *id) {
                continue;
            }
            let member = all
                .iter()
                .find(|r| r.id == *id)
                .ok_or("An area room is unavailable; grouping was not changed")?;
            wanted.push(member.clone());
        }
        let group = &wanted[0].coordinator;
        let split = all
            .iter()
            .any(|r| r.coordinator == *group && !ids.contains(&r.id));
        let base = if split {
            self.ungroup(&wanted[0])?;
            &wanted[0]
        } else {
            wanted
                .iter()
                .find(|r| r.id == *group)
                .ok_or("Area coordinator is unavailable")?
        };
        // A successful split establishes the new leader. Asking for topology
        // between joins could send the rest of the area back to its old group.
        for member in &wanted {
            if member.id != base.id && (split || member.coordinator != *group) {
                self.join_coordinator(member, base)?;
            }
        }
        Ok(())
    }
}
