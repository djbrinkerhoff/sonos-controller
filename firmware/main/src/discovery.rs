use crate::sonos::speaker_ip;
use std::net::{Ipv4Addr, SocketAddr};

pub const SSDP: &[u8] = concat!(
    "M-SEARCH * HTTP/1.1\r\n",
    "HOST: 239.255.255.250:1900\r\n",
    "MAN: \"ssdp:discover\"\r\n",
    "MX: 2\r\n",
    "ST: urn:schemas-upnp-org:device:ZonePlayer:1\r\n\r\n"
)
.as_bytes();
// A legacy-unicast query sent from an ephemeral port. The speaker replies directly.
pub const MDNS: &[u8] = b"PO\0\0\0\x01\0\0\0\0\0\0\x06_sonos\x04_tcp\x05local\0\0\x0c\0\x01";
pub fn answer(source: SocketAddr, packet: &[u8]) -> Option<Ipv4Addr> {
    let SocketAddr::V4(peer) = source else {
        return None;
    };
    if peer.port() == 5353 {
        return (packet.len() >= 12
            && packet.starts_with(&MDNS[..2])
            && packet[2] & 0x80 != 0
            && packet.windows(6).any(|part| part == b"_sonos"))
        .then_some(*peer.ip());
    }
    let text = std::str::from_utf8(packet).ok()?;
    if !text.to_ascii_lowercase().contains("zoneplayer") {
        return None;
    }
    text.lines()
        .filter_map(|s| s.split_once(':'))
        .find(|(k, _)| k.eq_ignore_ascii_case("location"))
        .and_then(|(_, v)| speaker_ip(v.trim()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_accept_speaker_replies() {
        let ssdp = SocketAddr::from(([10, 1, 1, 4], 1900));
        let mdns = SocketAddr::from(([10, 1, 1, 4], 5353));
        let ip = Ipv4Addr::new(10, 1, 1, 4);
        assert_eq!(
            answer(
                ssdp,
                b"HTTP/1.1 200 OK\r\nST: ZonePlayer\r\nLOCATION: http://10.1.1.4:1400/a\r\n"
            ),
            Some(ip)
        );
        assert!(answer(ssdp, b"Location: http://10.1.1.4/").is_none());
        assert!(answer(mdns, MDNS).is_none());
        let mut r = MDNS.to_vec();
        r[2] = 0x84;
        assert_eq!(answer(mdns, &r), Some(ip));
        r[0] = 0;
        assert!(answer(mdns, &r).is_none());
        for n in 0..12 {
            assert!(answer(mdns, &r[..n]).is_none())
        }
    }
}
