use crate::{
    model::Area,
    sonos::{Favorite, Transport},
};
use std::net::Ipv4Addr;
pub(super) enum Command {
    Connect {
        ssid: String,
        password: String,
        seed: String,
    },
    Refresh,
    Favorite(String, Favorite),
    Transport(String, Transport),
    Volume {
        id: String,
        group: bool,
        level: u8,
        unmute: bool,
    },
    Mute {
        id: String,
        group: bool,
        muted: bool,
    },
    Join {
        member: String,
        group: String,
    },
    Leave(String),
    Track(String, u32),
    SaveArea(String, String),
    Apply(Area),
}
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Target {
    Now(String),
    Tile { index: usize, generation: u32 },
}
#[derive(Clone)]
pub(super) struct Job {
    pub target: Target,
    pub uri: String,
    pub ip: Ipv4Addr,
    pub queued: u64,
}
