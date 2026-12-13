//! State shared by the worker and the touchscreen, independent of LVGL.
use crate::{
    Result,
    sonos::{Room, State},
};
use std::net::Ipv4Addr;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Now,
    Favorites,
    Rooms,
    Queue,
    Settings,
}
#[derive(Debug, Clone, Default)]
pub struct Selection {
    pub id: String,
    pub view: View,
}
impl Selection {
    pub fn room<'a>(&self, rooms: &'a [Room], preferred: &str) -> Option<&'a Room> {
        rooms
            .iter()
            .find(|r| r.id == self.id)
            .or_else(|| {
                rooms
                    .iter()
                    .find(|r| !preferred.is_empty() && r.name == preferred)
            })
            .or_else(|| rooms.first())
    }
}

pub const MAX_AREAS: usize = 8;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Area {
    pub slot: usize,
    pub name: String,
    pub ids: Vec<String>,
}
impl Area {
    /// Retain the original slot even if an earlier slot is empty or corrupt.
    pub fn decode(slot: usize, stored: &str) -> Option<Self> {
        let mut lines = stored.lines();
        let name = lines.next()?.to_string();
        let ids = lines
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect::<Vec<_>>();
        if name.is_empty() || slot >= MAX_AREAS || ids.is_empty() || ids.len() > 32 {
            return None;
        }
        Some(Self { slot, name, ids })
    }
    pub fn encode(&self) -> String {
        format!("{}\n{}", self.name, self.ids.join("\n"))
    }
    pub fn create(name: &str, selected: &str, rooms: &[Room], saved: &[Self]) -> Result<Self> {
        let name = name.trim();
        if name.is_empty() || name.len() > 32 || name.chars().any(char::is_control) {
            return Err("Enter an area name of 1 to 32 bytes".into());
        }
        let leader = &rooms
            .iter()
            .find(|r| r.id == selected)
            .ok_or("Selected room unavailable")?
            .coordinator;
        let mut ids: Vec<_> = rooms
            .iter()
            .filter(|r| r.coordinator == *leader)
            .map(|r| r.id.clone())
            .collect();
        // Restore the same coordinator, even when another room sorts first.
        ids.sort_by_key(|id| id != leader);
        if ids.len() > 32
            || ids
                .iter()
                .any(|id| id.is_empty() || id.contains(['\n', '\r']))
        {
            return Err("This group cannot be saved".into());
        }
        let slot = saved
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.slot)
            .or_else(|| (0..MAX_AREAS).find(|i| saved.iter().all(|a| a.slot != *i)))
            .ok_or("Eight areas saved. Reuse a name to replace one.")?;
        let area = Self {
            slot,
            name: name.into(),
            ids,
        };
        if area.encode().len() >= 4096 {
            return Err("Area is too large".into());
        }
        Ok(area)
    }
}
pub fn candidates(current: Option<Ipv4Addr>, manual: &str, stored: &str) -> Vec<Ipv4Addr> {
    let mut list = Vec::new();
    for ip in current
        .into_iter()
        .chain(manual.parse().ok())
        .chain(stored.lines().take(32).filter_map(|v| v.parse().ok()))
    {
        if !list.contains(&ip) {
            list.push(ip)
        }
    }
    list
}
pub fn progress(state: &State, elapsed_ms: u64) -> Option<(u32, u32)> {
    let length = state.duration.filter(|n| *n > 0)?;
    let extra = if state.summary.playback == "PLAYING" {
        (elapsed_ms / 1000).min(u32::MAX as u64) as u32
    } else {
        0
    };
    Some((state.position?.saturating_add(extra).min(length), length))
}

#[derive(Default)]
pub struct Retry {
    attempts: usize,
    next: u64,
}
impl Retry {
    pub fn ready(&self, ms: u64) -> bool {
        self.attempts < 4 && ms >= self.next
    }
    pub fn sent(&mut self, ms: u64) {
        self.next = ms + [10_000, 30_000, 60_000, 60_000][self.attempts.min(3)];
        self.attempts += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rooms() -> Vec<Room> {
        ["A", "B", "C"]
            .map(|id| Room {
                id: id.into(),
                name: format!("Room {id}"),
                ip: Ipv4Addr::LOCALHOST,
                coordinator: if id == "A" { "C" } else { id }.into(),
            })
            .into()
    }
    #[test]
    fn saved_areas_keep_their_slot_and_coordinator() {
        let old = Area::decode(2, "Downstairs\nA\nC").unwrap();
        assert_eq!(old.encode(), "Downstairs\nA\nC");
        let saved = vec![old];
        let area = Area::create("Downstairs", "A", &rooms(), &saved).unwrap();
        assert_eq!(area.ids, ["C", "A"]);
        assert_eq!(area.slot, 2);
        assert_eq!(
            Area::create("Alone", "B", &rooms(), &saved).unwrap().slot,
            0
        );
        assert!(Area::decode(0, "bad\n").is_none());
        let full = (0..8)
            .map(|slot| Area::decode(slot, &format!("Area {slot}\nA")).unwrap())
            .collect::<Vec<_>>();
        assert!(Area::create("New", "A", &rooms(), &full).is_err());
        assert_eq!(
            Area::create("Area 6", "A", &rooms(), &full).unwrap().slot,
            6
        );
        for invalid in ["  ", "a\nb", &"é".repeat(17)] {
            assert!(Area::create(invalid, "A", &rooms(), &[]).is_err())
        }
    }
    #[test]
    fn stable_selection_and_speaker_fallback() {
        let rooms = rooms();
        let mut sel = Selection::default();
        assert_eq!(sel.room(&rooms, "Room B").unwrap().id, "B");
        sel.id = "C".into();
        assert_eq!(sel.room(&rooms, "Room B").unwrap().id, "C");
        assert_eq!(sel.room(&rooms[..2], "Offline").unwrap().id, "A");
        let ips = candidates(
            Some(Ipv4Addr::LOCALHOST),
            "10.0.0.1",
            "bad\n10.0.0.1\n127.0.0.1\n10.0.0.2\n",
        );
        assert_eq!(
            ips.iter().map(ToString::to_string).collect::<Vec<_>>(),
            ["127.0.0.1", "10.0.0.1", "10.0.0.2"]
        );
    }
    #[test]
    fn cover_retry_is_bounded() {
        let mut r = Retry::default();
        for t in [0, 10_000, 40_000, 100_000] {
            assert!(r.ready(t));
            r.sent(t);
            assert!(!r.ready(t + 9999));
        }
        assert!(!r.ready(u64::MAX))
    }
    #[test]
    fn progress_stops_at_end_or_on_pause() {
        let mut state = State {
            duration: Some(74),
            position: Some(71),
            ..Default::default()
        };
        assert_eq!(progress(&state, 9000), Some((71, 74)));
        state.summary.playback = "PLAYING".into();
        assert_eq!(progress(&state, 1000), Some((72, 74)));
        assert_eq!(progress(&state, 9000), Some((74, 74)));
        state.duration = None;
        assert_eq!(progress(&state, 0), None);
    }
}
