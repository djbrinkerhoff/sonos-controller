//! GENA subscriptions are owned by the maintenance task. The HTTP callback
//! only records which views need refreshing, even during a NOTIFY burst.
use super::*;
use std::{
    net::Ipv4Addr,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU32},
    },
};

static SIGNAL: Signal = Signal::new();
static TARGETS: Mutex<Vec<Target>> = Mutex::new(Vec::new());
static DIRTY: AtomicU32 = AtomicU32::new(0);
static CONFIRMED: AtomicBool = AtomicBool::new(false);
pub(super) const TOPOLOGY: u32 = 2;
pub(super) const CONTENT: u32 = 4;
pub(super) fn pending() -> u32 {
    DIRTY.swap(0, Ordering::AcqRel)
}
pub(super) fn live() -> bool {
    CONFIRMED.load(Ordering::Acquire)
}
pub(super) fn wake() {
    SIGNAL.notify()
}
pub(super) fn start() -> Result<()> {
    SIGNAL.init()?;
    task(c"events", 8192, 4, maintenance)
}
pub(super) fn notify(service: &str) {
    let flag = match service {
        "ZoneGroupTopology" => TOPOLOGY,
        "ContentDirectory" => CONTENT,
        "AVTransport" | "RenderingControl" | "GroupRenderingControl" => 1,
        _ => return,
    };
    CONFIRMED.store(true, Ordering::Release);
    if DIRTY.fetch_or(flag, Ordering::AcqRel) == 0 {
        super::worker::wake()
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    ip: Ipv4Addr,
    service: &'static str,
}
pub(super) fn select(leader: Ipv4Addr, room: Ipv4Addr) {
    let targets = [
        Target {
            ip: leader,
            service: "AVTransport",
        },
        Target {
            ip: room,
            service: "RenderingControl",
        },
        Target {
            ip: leader,
            service: "GroupRenderingControl",
        },
        Target {
            ip: leader,
            service: "ZoneGroupTopology",
        },
        Target {
            ip: leader,
            service: "ContentDirectory",
        },
    ];
    let mut wanted = TARGETS.lock().unwrap();
    if *wanted != targets {
        CONFIRMED.store(false, Ordering::Release);
        *wanted = targets.into();
        wake();
    }
}
struct Subscription {
    target: Target,
    sid: String,
    renew_at: u64,
}
impl Subscription {
    fn request(&self, local: Ipv4Addr, remove: bool) -> Result<http::Reply> {
        let Target { ip, service } = self.target;
        let prefix = match service {
            "ZoneGroupTopology" => "",
            "ContentDirectory" => "/MediaServer",
            _ => "/MediaRenderer",
        };
        let url = format!("http://{ip}:1400{prefix}/{service}/Event");
        let callback = format!("<http://{local}:{}/notify/{service}>", server::PORT);
        let mut headers = Vec::with_capacity(3);
        if self.sid.is_empty() {
            headers.push((c"CALLBACK", callback.as_str()));
            headers.push((c"NT", "upnp:event"));
        } else {
            headers.push((c"SID", self.sid.as_str()));
        }
        let method = if remove {
            HTTP_METHOD_UNSUBSCRIBE
        } else {
            headers.push((c"TIMEOUT", "Second-600"));
            HTTP_METHOD_SUBSCRIBE
        };
        let reply = http::exchange(&url, method, &headers, None, 0)?;
        if reply.status != 200 {
            return Err(format!("Subscription HTTP {}", reply.status).into());
        }
        Ok(reply)
    }
    fn renew(&mut self, local: Ipv4Addr) -> Result<()> {
        let reply = match self.request(local, false) {
            Err(_) if !self.sid.is_empty() => {
                self.sid.clear();
                self.request(local, false)?
            }
            result => result?,
        };
        if !reply.sid.is_empty() {
            self.sid = reply.sid
        }
        if self.sid.is_empty() {
            return Err("Subscription did not include an SID".into());
        }
        let seconds = reply
            .timeout
            .strip_prefix("Second-")
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(600);
        self.renew_at = now() + u64::from(seconds) * 500;
        Ok(())
    }
}
extern "C" fn maintenance(_: *mut c_void) {
    let mut active = Vec::<Subscription>::new();
    let mut binding = None;
    loop {
        let current = network::address().map(|ip| (ip, network::generation()));
        if current != binding {
            active.clear();
            CONFIRMED.store(false, Ordering::Release);
            binding = current;
        }
        let mut next = now() + 30_000;
        if let Some((local, _)) = current {
            let targets = TARGETS.lock().unwrap().clone();
            active.retain(|sub| {
                if targets.contains(&sub.target) {
                    return true;
                }
                if !sub.sid.is_empty() {
                    let _ = sub.request(local, true);
                }
                false
            });
            for target in targets {
                if !active.iter().any(|s| s.target == target) {
                    active.push(Subscription {
                        target,
                        sid: String::new(),
                        renew_at: 0,
                    });
                }
            }
            for sub in &mut active {
                if !network::online() {
                    break;
                }
                if now() >= sub.renew_at
                    && let Err(e) = sub.renew(local)
                {
                    log!("Subscribe {}: {e}", sub.target.service);
                    CONFIRMED.store(false, Ordering::Release);
                    sub.renew_at = now() + 30_000;
                }
                next = next.min(sub.renew_at);
            }
        }
        SIGNAL.wait(next.saturating_sub(now()).clamp(100, 30_000) as u32);
    }
}
