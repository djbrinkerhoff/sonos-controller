use super::*;
use roxmltree::{Document, Node, ParsingOptions};
use std::fmt::Write;

pub(super) type Fields = BTreeMap<String, String>;
pub(super) trait FieldsExt {
    fn required(&self, key: &str) -> Result<&str>;
    fn value(&self, key: &str) -> &str;
    fn num(&self, key: &str) -> Result<u32> {
        number(self.required(key)?)
    }
}
impl FieldsExt for Fields {
    fn required(&self, key: &str) -> Result<&str> {
        self.get(key)
            .map(String::as_str)
            .ok_or_else(|| format!("Missing Sonos field {key}").into())
    }
    fn value(&self, key: &str) -> &str {
        self.get(key).map_or("", String::as_str)
    }
}

// A few speakers return fragments with namespace prefixes inherited from
// an outer envelope. Supply just these common bindings on a synthetic root
// when needed. Never rewrite the original URI or resMD sent back to Sonos.
fn parse<T>(xml: &str, f: impl FnOnce(Node<'_, '_>) -> Result<T>) -> Result<T> {
    const INVALID: &str = "Invalid or oversized Sonos XML response";
    if xml.len() > MAX_XML || xml.contains("<!DOCTYPE") || xml.contains('\0') {
        return Err(INVALID.into());
    }
    let options = || ParsingOptions {
        allow_dtd: false,
        nodes_limit: 16384,
        ..Default::default()
    };
    match Document::parse_with_options(xml, options()) {
        Ok(doc) => f(doc.root_element()),
        Err(roxmltree::Error::UnknownNamespace(..)) => {
            let text = xml.trim_start_matches('\u{feff}').trim_start();
            let xml = if text.starts_with("<?xml ") {
                text.split_once("?>").ok_or(INVALID)?.1
            } else {
                text
            };
            let bound = format!(
                r#"<wrapper xmlns:s="urn:soap" xmlns:u="urn:upnp" xmlns:dc="urn:dc" xmlns:upnp="urn:upnp" xmlns:r="urn:r">{xml}</wrapper>"#
            );
            let doc = Document::parse_with_options(&bound, options()).map_err(|_| INVALID)?;
            let mut roots = doc.root_element().children().filter(Node::is_element);
            let root = roots.next().ok_or(INVALID)?;
            if roots.next().is_some() {
                return Err(INVALID.into());
            }
            f(root)
        }
        Err(_) => Err(INVALID.into()),
    }
}
fn attr<'a>(n: Node<'a, '_>, key: &str) -> &'a str {
    n.attribute(key).unwrap_or("")
}
fn text(n: Node<'_, '_>, key: &str) -> String {
    n.children()
        .find(|c| c.tag_name().name() == key)
        .and_then(|c| c.text())
        .unwrap_or("")
        .into()
}
fn find<'a>(n: Node<'a, '_>, key: &str) -> &'a str {
    n.descendants()
        .find(|c| c.tag_name().name() == key)
        .and_then(|c| c.text())
        .unwrap_or("")
}
pub(super) fn escape(out: &mut String, value: &str) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
}
pub(super) fn envelope(urn: &str, action: &str, args: &[(&str, &str)]) -> String {
    let mut body = format!(
        r#"<?xml version="1.0"?><s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{action} xmlns:u="{urn}">"#
    );
    for (key, value) in args {
        let _ = write!(&mut body, "<{key}>");
        escape(&mut body, value);
        let _ = write!(&mut body, "</{key}>");
    }
    let _ = write!(&mut body, "</u:{action}></s:Body></s:Envelope>");
    body
}
pub(super) fn response(xml: &str) -> Result<Fields> {
    parse(xml, |root| {
        if root.tag_name().name() != "Envelope" {
            return Err("Missing SOAP envelope".into());
        }
        let mut bodies = root.children().filter(|c| c.tag_name().name() == "Body");
        let body = bodies.next().ok_or("Missing SOAP body")?;
        let mut parts = body.children().filter(Node::is_element);
        let response = parts.next().ok_or("Missing SOAP response")?;
        if bodies.next().is_some() || parts.next().is_some() {
            return Err("Ambiguous SOAP response".into());
        }
        if response.tag_name().name() == "Fault" {
            return Err(Error::Fault(format!(
                "Sonos error {}: {}",
                find(response, "errorCode"),
                find(response, "errorDescription")
            )));
        }
        if !response.tag_name().name().ends_with("Response") {
            return Err("Unexpected SOAP response".into());
        }
        Ok(response
            .children()
            .filter(Node::is_element)
            .map(|c| {
                (
                    c.tag_name().name().to_owned(),
                    c.text().unwrap_or("").to_owned(),
                )
            })
            .collect())
    })
}

pub(super) fn rooms(xml: &str) -> Result<Vec<Room>> {
    parse(xml, |root| {
        let groups = root
            .descendants()
            .find(|n| n.tag_name().name() == "ZoneGroups")
            .ok_or("Missing Sonos room topology")?;
        let mut rooms = vec![];
        for group in groups.children().filter(Node::is_element) {
            let coordinator = attr(group, "Coordinator");
            for member in group
                .children()
                .filter(|n| n.tag_name().name() == "ZoneGroupMember")
            {
                let id = attr(member, "UUID");
                if attr(member, "Invisible") == "1" || id.is_empty() {
                    continue;
                }
                if let Some(ip) = speaker_ip(attr(member, "Location")) {
                    rooms.push(Room {
                        id: id.into(),
                        name: attr(member, "ZoneName").into(),
                        ip,
                        coordinator: coordinator.into(),
                    });
                }
            }
        }
        rooms.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(rooms)
    })
}

pub(super) fn services(xml: &str) -> Result<Services> {
    parse(xml, |root| {
        let mut map = BTreeMap::new();
        for e in root.children().filter(|n| n.tag_name().name() == "Service") {
            let Ok(id) = attr(e, "Id").parse::<u16>() else {
                continue;
            };
            let provider = match attr(e, "Name") {
                "Apple Music" => Some(Provider::AppleMusic),
                "Sonos Radio" => Some(Provider::SonosRadio),
                _ => None,
            };
            map.entry(id)
                .and_modify(|p| {
                    if *p != provider {
                        *p = None
                    }
                })
                .or_insert(provider);
        }
        Ok(map.into_iter().filter_map(|(k, v)| Some((k, v?))).collect())
    })
}

// Identity comes from the household service list. All supplied IDs must agree.
pub(super) fn classify(uri: &str, metadata: &str, services: &Services) -> Result<(Provider, bool)> {
    const UNSUPPORTED: &str = "Only Apple Music and Sonos Radio favorites can be played";
    if uri.is_empty() {
        return Err(UNSUPPORTED.into());
    }
    let mut id = None;
    let record = |id: &mut Option<u16>, value: u32| -> Result<()> {
        let value = u16::try_from(value).map_err(|_| UNSUPPORTED)?;
        if id.replace(value).is_some_and(|old| old != value) {
            return Err(UNSUPPORTED.into());
        }
        Ok(())
    };
    if let Some((_, query)) = uri.split_once('?') {
        for value in query.split('&').filter_map(|p| p.strip_prefix("sid=")) {
            record(&mut id, number(value)?)?
        }
    }
    parse(metadata, |root| {
        for e in root.descendants().filter(|c| c.tag_name().name() == "desc") {
            if let Some(s) = e.text().and_then(|s| s.strip_prefix("SA_RINCON")) {
                let ty = number(s.split('_').next().unwrap_or_default())?;
                if ty % 256 != 7 {
                    return Err(UNSUPPORTED.into());
                }
                record(&mut id, ty / 256)?;
            }
        }
        let provider = services.get(&id.ok_or(UNSUPPORTED)?).ok_or(UNSUPPORTED)?;
        let radio = find(root, "class").contains("audioBroadcast")
            || ["x-sonosapi-stream:", "x-sonosapi-radio:", "x-sonosapi-hls:"]
                .iter()
                .any(|p| uri.starts_with(p));
        Ok((*provider, radio))
    })
}

pub(super) fn favorites(xml: &str, services: &Services, expected: u32) -> Result<Vec<Favorite>> {
    parse(xml, |root| {
        // Compare the page size before filtering. Unsupported and promotional
        // entries still count towards the next Sonos browse offset.
        let items = root
            .children()
            .filter(|n| matches!(n.tag_name().name(), "item" | "container"));
        if items.clone().count() != expected as usize {
            return Err("Inconsistent favorites response".into());
        }
        let mut list = vec![];
        for item in items {
            let uri = text(item, "res");
            let metadata = text(item, "resMD");
            let Ok((provider, radio)) = classify(&uri, &metadata, services) else {
                continue;
            };
            list.push(Favorite {
                id: attr(item, "id").into(),
                title: text(item, "title"),
                uri,
                metadata,
                art: text(item, "albumArtURI"),
                provider,
                radio,
            });
        }
        Ok(list)
    })
}

fn track(item: Node<'_, '_>) -> Track {
    let mut artist = text(item, "creator");
    if artist.is_empty() {
        artist = text(item, "artist");
    }
    Track {
        title: text(item, "title"),
        artist,
        album: text(item, "album"),
        art: text(item, "albumArtURI"),
    }
}
pub(super) fn queue(xml: &str, start: u32) -> Result<Vec<QueueItem>> {
    parse(xml, |root| {
        root.children()
            .filter(|n| n.tag_name().name() == "item")
            .enumerate()
            .map(|(i, item)| {
                Ok(QueueItem {
                    number: start
                        .checked_add(i as u32 + 1)
                        .ok_or("Invalid track number")?,
                    track: track(item),
                })
            })
            .collect()
    })
}
pub(super) fn metadata(fields: &Fields) -> Result<Track> {
    let mut t = match fields.value("TrackMetaData") {
        "" | "NOT_IMPLEMENTED" => Track::default(),
        xml => parse(xml, |root| {
            Ok(track(
                root.descendants()
                    .find(|n| matches!(n.tag_name().name(), "item" | "container"))
                    .unwrap_or(root),
            ))
        })?,
    };
    if t.title.is_empty() {
        let uri = fields.value("TrackURI");
        if uri.starts_with("x-sonos-htastream:") {
            t.title = "TV".into()
        } else if uri.starts_with("x-rincon-stream:") {
            t.title = "Line-In".into()
        }
    }
    Ok(t)
}
