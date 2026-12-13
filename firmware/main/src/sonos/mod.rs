//! Transport-independent Sonos protocol. Only complete reads are published.
//! The transport sends each request once and never retries mutations.
mod client;
mod xml;

use crate::{Error, Result};
pub use client::{Client, Request, Transport};
use std::{collections::BTreeMap, net::Ipv4Addr};

pub const MAX_XML: usize = 512 * 1024;
pub type Services = BTreeMap<u16, Provider>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    pub id: String,
    pub name: String,
    pub ip: Ipv4Addr,
    pub coordinator: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    AppleMusic,
    SonosRadio,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Favorite {
    pub id: String,
    pub title: String,
    pub uri: String,
    pub metadata: String,
    pub art: String,
    pub provider: Provider,
    pub radio: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct QueueItem {
    pub number: u32,
    pub track: Track,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Level {
    pub volume: u8,
    pub muted: bool,
}
impl Level {
    pub fn displayed(self) -> u8 {
        if self.muted { 0 } else { self.volume }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub track: Track,
    pub playback: String,
}
impl Summary {
    pub fn playing(&self) -> bool {
        matches!(self.playback.as_str(), "PLAYING" | "TRANSITIONING")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub summary: Summary,
    pub actions: String,
    pub room: Level,
    pub group: Level,
    pub number: u32,
    pub position: Option<u32>,
    pub duration: Option<u32>,
}

impl State {
    pub fn supports(&self, action: &str) -> bool {
        self.actions.split(',').any(|s| s.trim() == action)
    }
    pub fn toggle_action(&self) -> Transport {
        if self.summary.playback != "PLAYING" {
            Transport::Play
        } else if self.supports("Pause") {
            Transport::Pause
        } else {
            Transport::Stop
        }
    }
}

pub fn speaker_ip(url: &str) -> Option<Ipv4Addr> {
    url.strip_prefix("http://")?
        .split([':', '/'])
        .next()?
        .parse()
        .ok()
}

fn number(value: &str) -> Result<u32> {
    if value.len() <= 10
        && value.bytes().all(|c| c.is_ascii_digit())
        && let Ok(n @ 0..=2_147_483_647) = value.parse()
    {
        return Ok(n);
    }
    Err("Missing or invalid Sonos number".into())
}

pub fn clock(time: &str) -> Option<u32> {
    let mut seconds = 0_u32;
    let mut n = 0;
    for s in time.split(':') {
        n += 1;
        let part = number(s).ok()?;
        if n > 3 || (n > 1 && part >= 60) {
            return None;
        }
        seconds = seconds.checked_mul(60)?.checked_add(part)?;
    }
    (n >= 2 && seconds <= i32::MAX as u32).then_some(seconds)
}

#[cfg(test)]
mod tests;
