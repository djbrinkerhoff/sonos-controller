use super::*;
use crate::discovery;
use std::{
    net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket},
    sync::{
        Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32},
    },
    time::Duration,
};

static ONLINE: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
static RETRY: Signal = Signal::new();
static RADIO_LOCK: Mutex<()> = Mutex::new(());
static GENERATION: AtomicU32 = AtomicU32::new(0);

// A firmware upload, an explicit connection change and standby must not
// interrupt each other. The reconnect task uses this same lock.
pub(super) fn reserve_radio() -> Result<MutexGuard<'static, ()>> {
    RADIO_LOCK.try_lock().map_err(|_| "Wi-Fi is busy".into())
}

pub(super) fn online() -> bool {
    ONLINE.load(Ordering::Acquire)
}
pub(super) fn generation() -> u32 {
    GENERATION.load(Ordering::Acquire)
}
pub(super) fn address() -> Option<Ipv4Addr> {
    if !online() {
        return None;
    }
    let mut info = esp_netif_ip_info_t::default();
    unsafe {
        let netif = esp_netif_get_handle_from_ifkey(c"WIFI_STA_DEF".as_ptr());
        if netif.is_null() || esp_netif_get_ip_info(netif, &mut info) != 0 || info.ip.addr == 0 {
            return None;
        }
    }
    Some(Ipv4Addr::from(info.ip.addr.to_ne_bytes()))
}
extern "C" fn event(_: *mut c_void, base: esp_event_base_t, id: i32, _: *mut c_void) {
    let got_ip = unsafe { base == IP_EVENT && id == TAB5_GOT_IP as i32 };
    if got_ip {
        GENERATION.fetch_add(1, Ordering::Release);
    }
    ONLINE.store(got_ip && STARTED.load(Ordering::Acquire), Ordering::Release);
    RETRY.notify();
    super::events::wake();
}

extern "C" fn reconnect(_: *mut c_void) {
    let mut backoff = 1000;
    loop {
        RETRY.wait(u32::MAX);
        while STARTED.load(Ordering::Acquire) && !online() {
            RETRY.wait(backoff);
            let _radio = RADIO_LOCK.lock().unwrap();
            if STARTED.load(Ordering::Acquire) && !online() {
                unsafe {
                    esp_wifi_connect();
                }
                backoff = (backoff * 2).min(60_000);
            }
        }
        backoff = 1000;
    }
}

pub(super) fn init() -> Result<()> {
    RETRY.init()?;
    unsafe {
        check(esp_netif_init(), "Network init")?;
        check(esp_event_loop_create_default(), "Event loop")?;
        if esp_netif_create_default_wifi_sta().is_null() {
            return Err("Wi-Fi station unavailable".into());
        }
        check(tab5_wifi_init(), "Wi-Fi init")?;
        check(
            esp_event_handler_register(
                WIFI_EVENT,
                TAB5_DISCONNECTED as i32,
                Some(event),
                ptr::null_mut(),
            ),
            "Wi-Fi events",
        )?;
        check(
            esp_event_handler_register(IP_EVENT, TAB5_GOT_IP as i32, Some(event), ptr::null_mut()),
            "IP events",
        )?;
        check(esp_wifi_set_storage(WIFI_STORAGE_RAM), "Wi-Fi storage")?;
        check(esp_wifi_set_mode(WIFI_MODE_STA), "Wi-Fi station mode")?;
    }
    task(c"wifi_retry", 4096, 3, reconnect)
}
fn stop() -> Result<bool> {
    if !STARTED.swap(false, Ordering::AcqRel) {
        return Ok(false);
    }
    ONLINE.store(false, Ordering::Release);
    RETRY.notify();
    let result = unsafe { esp_wifi_stop() };
    if result != 0 {
        STARTED.store(true, Ordering::Release);
        RETRY.notify();
    }
    check(result, "Stop Wi-Fi")?;
    Ok(true)
}
fn start() -> Result<()> {
    check(unsafe { esp_wifi_start() }, "Start Wi-Fi")?;
    STARTED.store(true, Ordering::Release);
    power_save(false);
    let result = unsafe { esp_wifi_connect() };
    if result != 0 {
        RETRY.notify();
    }
    check(result, "Connect Wi-Fi")
}
pub(super) fn connect(ssid: &str, password: &str) -> Result<()> {
    if ssid.is_empty() || ssid.len() > 32 || password.len() > 63 {
        return Err("Check Wi-Fi name and password length".into());
    }
    let mut config = wifi_config_t::default();
    let sta = unsafe { &mut config.sta };
    sta.ssid[..ssid.len()].copy_from_slice(ssid.as_bytes());
    sta.password[..password.len()].copy_from_slice(password.as_bytes());
    {
        let _radio = reserve_radio()?;
        stop()?;
        check(
            unsafe { esp_wifi_set_config(WIFI_IF_STA, &mut config) },
            "Wi-Fi configuration",
        )?;
        start()?;
    }
    for _ in 0..200 {
        if online() {
            return Ok(());
        }
        delay(100)
    }
    Err("Wi-Fi connection timed out. Check credentials and 2.4 GHz coverage.".into())
}
pub(super) fn power_save(save: bool) {
    if STARTED.load(Ordering::Acquire) {
        let mode = if save {
            WIFI_PS_MAX_MODEM
        } else {
            WIFI_PS_NONE
        };
        if let Err(e) = check(unsafe { esp_wifi_set_ps(mode) }, "Wi-Fi power save") {
            log!("{e}");
        }
    }
}

pub(super) fn suspended<T>(f: impl FnOnce() -> T) -> Result<T> {
    let _guard = reserve_radio()?;
    let active = stop()?;
    let result = f();
    if active {
        start()?;
    }
    Ok(result)
}

pub(super) fn reachable(ip: Ipv4Addr) -> bool {
    TcpStream::connect_timeout(&SocketAddr::from((ip, 1400)), Duration::from_millis(1500)).is_ok()
}
pub(super) fn discover() -> Result<Ipv4Addr> {
    let socket =
        UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).map_err(|_| "Cannot open discovery socket")?;
    socket
        .set_read_timeout(Some(Duration::from_millis(250)))
        .map_err(|_| "Discovery timeout unavailable")?;
    let mut buffer = vec![0u8; 4096];
    let began = now();
    let mut sent = 0;
    let mut first = None;
    let mut seen = [Vec::new(), Vec::new()];
    while now() - began < 6000 {
        if sent < 5 && now() - began >= 1000 * sent {
            let _ = socket.send_to(discovery::SSDP, (Ipv4Addr::new(239, 255, 255, 250), 1900));
            let _ = socket.send_to(discovery::MDNS, (Ipv4Addr::new(224, 0, 0, 251), 5353));
            sent += 1;
        }
        let Ok((n, from)) = socket.recv_from(&mut buffer) else {
            continue;
        };
        if let Some(ip) = discovery::answer(from, &buffer[..n]) {
            first.get_or_insert(ip);
            if TAB5_FORGET == 0 {
                break;
            }
            let group = &mut seen[usize::from(from.port() == 5353)];
            if !group.contains(&ip) {
                group.push(ip)
            }
        }
    }
    if TAB5_FORGET != 0 {
        log!("discovery: SSDP {:?}, mDNS {:?}", seen[0], seen[1]);
    }
    first.ok_or_else(|| "No Sonos speaker found. Enter a speaker IP in Settings.".into())
}
