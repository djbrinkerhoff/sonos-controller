use super::*;
use std::cell::{Cell, RefCell};

fn ip(n: u8) -> Ipv4Addr {
    Ipv4Addr::new(10, 0, 0, n)
}
fn room(n: u8) -> Room {
    Room {
        id: format!("R{n}"),
        name: format!("Room {n}"),
        ip: ip(n),
        coordinator: "stale".into(),
    }
}
fn esc(value: &str) -> String {
    let mut out = String::new();
    xml::escape(&mut out, value);
    out
}
fn soap(fields: &str) -> String {
    format!(
        r#"<s:Envelope xmlns:s="urn:soap"><s:Body><u:Response xmlns:u="urn:test">{fields}</u:Response></s:Body></s:Envelope>"#
    )
}
fn field(k: &str, v: &str) -> String {
    format!("<{k}>{}</{k}>", esc(v))
}
fn topology(groups: &[u8]) -> String {
    let mut xml = String::from("<ZoneGroups>");
    for (i, leader) in groups.iter().enumerate() {
        let n = i + 1;
        xml += &format!(
            r#"<ZoneGroup Coordinator="R{leader}"><ZoneGroupMember UUID="R{n}" ZoneName="Room {n}" Location="http://10.0.0.{n}:1400/x"/></ZoneGroup>"#
        );
    }
    xml += "</ZoneGroups>";
    soap(&field("ZoneGroupState", &xml))
}
fn metadata(id: &str, kind: &str) -> String {
    format!(
        "<DIDL-Lite><item><desc>SA_RINCON{id}_ACCOUNT</desc><class>{kind}</class></item></DIDL-Lite>"
    )
}
fn item(uri: &str, metadata: &str) -> String {
    format!(
        "<DIDL-Lite><item id=\"a\"><dc:title>Good &amp; Bad</dc:title>{}{}<upnp:albumArtURI>/art</upnp:albumArtURI></item></DIDL-Lite>",
        field("res", uri),
        field("resMD", metadata)
    )
}
fn services() -> String {
    soap(&field(
        "AvailableServiceDescriptorList",
        r#"<Services><Service Id="3" Name="Apple Music"/><Service Id="4" Name="Sonos Radio"/><Service Id="8" Name="Other"/></Services>"#,
    ))
}
fn page(data: &str, n: u32, total: u32, update: u32) -> String {
    soap(&format!(
        "<NumberReturned>{n}</NumberReturned><TotalMatches>{total}</TotalMatches><UpdateID>{update}</UpdateID>{}",
        field("Result", data)
    ))
}
fn arguments(req: &Request) -> Vec<String> {
    let doc = roxmltree::Document::parse(&req.body).unwrap();
    let cmd = doc
        .descendants()
        .find(|e| e.tag_name().name() == req.action)
        .unwrap();
    assert_eq!(cmd.tag_name().namespace(), Some(req.service.as_str()));
    cmd.children()
        .filter(|e| e.is_element())
        .map(|e| e.tag_name().name().to_string())
        .collect()
}
fn actions(reqs: &[Request]) -> Vec<&'static str> {
    reqs.iter().map(|r| r.action).collect()
}
#[test]
fn xml_limits_and_addresses() {
    assert_eq!(speaker_ip("http://10.0.0.4:1400/path"), Some(ip(4)));
    for url in [
        "http://1.2.3",
        "http://1.2.3.256",
        "http://speaker.local/path",
        "https://10.0.0.4/",
    ] {
        assert_eq!(speaker_ip(url), None)
    }
    assert_eq!(esc("<&>\"'"), "&lt;&amp;&gt;&quot;&apos;");
    assert_eq!(xml::response(&soap("<X>A&amp;B</X>")).unwrap()["X"], "A&B");
    for bad in [
        "<broken>",
        "<!DOCTYPE a><a/>",
        "<a/>",
        "<html><Body><PlayResponse/></Body></html>",
        "<Envelope><Body><Play/></Body></Envelope>",
        "<Envelope><Body><PlayResponse/><Fault/></Body></Envelope>",
        &"x".repeat(MAX_XML + 1),
        &soap(&"<a/>".repeat(20000)),
    ] {
        assert!(xml::response(bad).is_err());
    }
    let fault = "<s:Envelope><s:Body><s:Fault><detail><errorCode>701</errorCode><errorDescription>bad</errorDescription></detail></s:Fault></s:Body></s:Envelope>";
    assert_eq!(
        xml::response(fault),
        Err(Error::Fault("Sonos error 701: bad".into()))
    );
    for bad in [
        "",
        "5",
        "1:",
        "1:0:0:0",
        "0:60",
        "2:61:11",
        "NOT_IMPLEMENTED",
        "1000000:0:0",
        "100000000:0:0",
    ] {
        assert_eq!(clock(bad), None)
    }
    assert_eq!(clock("03:25"), Some(205));
    assert_eq!(clock("1:00:00"), Some(3600));
    assert_eq!(clock("0:03:25"), Some(205));
}
#[test]
fn favorites_fail_closed() {
    let services =
        xml::services(&xml::response(&services()).unwrap()["AvailableServiceDescriptorList"])
            .unwrap();
    assert_eq!(services.len(), 2);
    let parse = |u: &str, m: &str| xml::favorites(&item(u, m), &services, 1).unwrap();
    let apple = metadata("775", "musicTrack");
    let f = &parse("x-sonos-http:track?sid=3", &apple)[0];
    assert_eq!(
        (&f.title, &f.art, f.provider, f.radio),
        (
            &"Good & Bad".to_string(),
            &"/art".to_string(),
            Provider::AppleMusic,
            false
        )
    );
    assert_eq!(f.metadata, apple);
    let radio = &parse(
        "x-sonosapi-stream:station?sid=4",
        &metadata("1031", "audioBroadcast"),
    )[0];
    assert!(radio.radio);
    assert_eq!(radio.provider, Provider::SonosRadio);
    for uri in [
        "",
        "uri?sid=4",
        "uri?sid=3&sid=4",
        "uri?sid=8",
        "uri?sid=bad",
        "uri?sid=65536",
    ] {
        assert!(parse(uri, &apple).is_empty())
    }
    for md in ["<broken>", "", &metadata("2055", ""), &metadata("776", "")] {
        assert!(parse("uri?sid=3", md).is_empty())
    }
    assert!(xml::services(r#"<Services><Service Id="3" Name="Apple Music"/><Service Id="3" Name="Other"/></Services>"#).unwrap().is_empty());
}
#[test]
fn topology_is_filtered_sorted_and_cached() {
    let rooms = xml::rooms(
        r#"<Event><ZoneGroups><ZoneGroup Coordinator="B">
        <ZoneGroupMember UUID="B" ZoneName="Studio" Location="http://10.0.0.2:1400/x"/>
        <ZoneGroupMember UUID="A" ZoneName="Den" Location="http://10.0.0.1:1400/x"/>
        <ZoneGroupMember UUID="C" Invisible="1" Location="http://10.0.0.3:1400/x"/>
        <ZoneGroupMember UUID="D" Location="http://speaker.local:1400/x"/>
    </ZoneGroup></ZoneGroups></Event>"#,
    )
    .unwrap();
    assert_eq!(rooms.len(), 2);
    assert_eq!(rooms[0].name, "Den");
    assert_eq!(rooms[0].coordinator, "B");
    assert_eq!(rooms[1].id, "B");
    assert!(xml::rooms("<Event/>").is_err());
    let log = RefCell::new(Vec::new());
    let mut client = Client::new(|q| {
        log.borrow_mut().push(q.clone());
        Ok(if q.action == "GetZoneGroupState" {
            topology(&[2, 2])
        } else {
            soap("")
        })
    });
    client.transport(&room(1), Transport::Play).unwrap();
    assert_eq!(actions(&log.borrow()), ["GetZoneGroupState", "Play"]);
    assert_eq!(log.borrow()[1].ip, ip(2));
    assert_eq!(arguments(&log.borrow()[1]), ["InstanceID", "Speed"]);
    assert_eq!(log.borrow()[0].path, "/ZoneGroupTopology/Control");
    assert!(
        log.borrow()[0]
            .service
            .contains("schemas-rinconnetworks-com")
    );
    client.transport(&room(1), Transport::Pause).unwrap();
    assert_eq!(log.borrow().len(), 3);
    client.invalidate();
    client.transport(&room(1), Transport::Stop).unwrap();
    assert_eq!(log.borrow()[3].action, "GetZoneGroupState");
    assert!(client.transport(&room(3), Transport::Play).is_err());
    assert_eq!(log.borrow().len(), 6);
}
#[test]
fn paging_and_playback_preserve_arguments() {
    let log = RefCell::new(Vec::new());
    let mut client = Client::new(|q| {
        log.borrow_mut().push(q.clone());
        Ok(match q.action {
            "GetZoneGroupState" => topology(&[2, 2]),
            "ListAvailableServices" => services(),
            "Browse" => {
                assert_eq!(q.path, "/MediaServer/ContentDirectory/Control");
                assert_eq!(
                    arguments(q),
                    [
                        "ObjectID",
                        "BrowseFlag",
                        "Filter",
                        "StartingIndex",
                        "RequestedCount",
                        "SortCriteria"
                    ]
                );
                let data = if q.body.contains("<StartingIndex>1</StartingIndex>") {
                    item(
                        "x-sonosapi-stream:radio?sid=4",
                        &metadata("1031", "audioBroadcast"),
                    )
                } else {
                    item(
                        "x-sonos-http:song?sid=3&x=1",
                        &metadata("775", "musicTrack"),
                    )
                };
                page(&data, 1, 2, 7)
            }
            "AddURIToQueue" => soap("<FirstTrackNumberEnqueued>2</FirstTrackNumberEnqueued>"),
            _ => soap(""),
        })
    });
    let list = client.favorites(ip(1)).unwrap();
    assert_eq!(list.len(), 2);
    assert!(list[1].radio);
    log.borrow_mut().clear();
    client.play_favorite(&room(1), &list[0]).unwrap();
    let sent = log.take();
    assert_eq!(
        actions(&sent),
        [
            "GetZoneGroupState",
            "RemoveAllTracksFromQueue",
            "AddURIToQueue",
            "SetAVTransportURI",
            "Seek",
            "Play"
        ]
    );
    assert!(sent[1..].iter().all(|q| q.ip == ip(2)));
    assert_eq!(
        arguments(&sent[2]),
        [
            "InstanceID",
            "EnqueuedURI",
            "EnqueuedURIMetaData",
            "DesiredFirstTrackNumberEnqueued",
            "EnqueueAsNext"
        ]
    );
    assert!(sent[2].body.contains("sid=3&amp;x=1"));
    assert!(sent[3].body.contains("x-rincon-queue:R2#0"));
    assert!(sent[4].body.contains("<Target>2</Target>"));
    client.play_favorite(&room(1), &list[1]).unwrap();
    assert_eq!(actions(&log.borrow()), ["SetAVTransportURI", "Play"]);
    assert!(
        log.borrow()[0]
            .body
            .contains("x-sonosapi-stream:radio?sid=4")
    );
    let mut fake = list[0].clone();
    fake.uri = "other?sid=8".into();
    assert!(client.play_favorite(&room(1), &fake).is_err());
    assert_eq!(log.borrow().len(), 2);
}
#[test]
fn never_publish_partial_or_stale_data() {
    for problem in ["revision", "empty", "oversize", "preempt"] {
        let mut start = 0;
        let mut client = Client::new(|q| {
            Ok(if q.action == "ListAvailableServices" {
                services()
            } else {
                start += 1;
                page(
                    if problem == "empty" {
                        "<DIDL-Lite/>"
                    } else {
                        "<DIDL-Lite><item/></DIDL-Lite>"
                    },
                    u32::from(problem != "empty"),
                    if problem == "oversize" { 1001 } else { 2 },
                    start,
                )
            })
        });
        if problem == "preempt" {
            client.interrupt = || true;
        }
        let err = client.favorites(ip(1)).unwrap_err();
        assert_eq!(err == Error::Preempted, problem == "preempt");
    }
}
#[test]
fn queue_window_and_seek() {
    const DIDL: &str = "<DIDL-Lite><item><dc:title>One</dc:title><dc:creator>Artist A</dc:creator><upnp:album>Al</upnp:album><upnp:albumArtURI>/a</upnp:albumArtURI></item><item><dc:title>Two</dc:title><upnp:artist>Artist B</upnp:artist></item></DIDL-Lite>";
    for bad in ["<broken>", &"x".repeat(MAX_XML + 1)] {
        assert!(xml::queue(bad, 0).is_err());
    }
    let active = Cell::new(true);
    let log = RefCell::new(Vec::new());
    let mut c = Client::new(|q| {
        log.borrow_mut().push(q.clone());
        Ok(match q.action {
            "GetZoneGroupState" => topology(&[2, 2]),
            "Browse" => page(DIDL, 2, 37, 1),
            "GetMediaInfo" if active.get() => soap("<CurrentURI>x-rincon-queue:R2#0</CurrentURI>"),
            _ => soap(""),
        })
    });
    let (page, n) = c.queue(&room(1), 4, 250).unwrap();
    assert_eq!(n, 37);
    assert_eq!(page.len(), 2);
    assert_eq!(page[0].number, 5);
    assert_eq!(page[1].number, 6);
    assert_eq!(
        page[0].track,
        Track {
            title: "One".into(),
            artist: "Artist A".into(),
            album: "Al".into(),
            art: "/a".into()
        }
    );
    assert_eq!(page[1].track.artist, "Artist B");
    let sent = log.take();
    assert_eq!(sent[1].ip, ip(2));
    for s in [
        "<ObjectID>Q:0</ObjectID>",
        "<StartingIndex>4</StartingIndex>",
        "<RequestedCount>100</RequestedCount>",
        "dc:title,res,dc:creator,upnp:artist,upnp:album,upnp:albumArtURI",
    ] {
        assert!(sent[1].body.contains(s))
    }
    assert!(c.queue(&room(1), 0, 0).is_err());
    assert!(c.play_track(&room(1), 0).is_err());
    c.play_track(&room(1), 6).unwrap();
    let sent = log.take();
    assert_eq!(actions(&sent), ["GetMediaInfo", "Seek", "Play"]);
    assert_eq!(arguments(&sent[1]), ["InstanceID", "Unit", "Target"]);
    assert!(
        sent[1]
            .body
            .contains("<Unit>TRACK_NR</Unit><Target>6</Target>")
    );
    assert!(sent[2].body.contains("<Speed>1</Speed>"));
    active.set(false);
    c.play_track(&room(1), 4).unwrap();
    let sent = log.take();
    assert_eq!(
        actions(&sent),
        ["GetMediaInfo", "SetAVTransportURI", "Seek", "Play"]
    );
    assert!(sent[1].body.contains("x-rincon-queue:R2#0"));
}
#[test]
fn room_and_group_levels_go_to_different_targets() {
    let log = RefCell::new(Vec::new());
    let mut c = Client::new(|q| {
        log.borrow_mut().push(q.clone());
        Ok(match q.action {
            "GetZoneGroupState" => topology(&[2, 2]),
            "GetVolume" => soap("<CurrentVolume>12</CurrentVolume>"),
            "GetMute" | "GetGroupMute" => soap("<CurrentMute>1</CurrentMute>"),
            "GetGroupVolume" => soap("<CurrentVolume>40</CurrentVolume>"),
            "GetPositionInfo" => soap(&format!(
                "<Track>7</Track><RelTime>0:01:30</RelTime><TrackDuration>0:04:00</TrackDuration>{}",
                field(
                    "TrackMetaData",
                    "<DIDL-Lite><item><dc:title>Song</dc:title><dc:creator>Artist</dc:creator><upnp:album>Album</upnp:album><upnp:albumArtURI>/art</upnp:albumArtURI></item></DIDL-Lite>"
                )
            )),
            "GetTransportInfo" => soap("<CurrentTransportState>PLAYING</CurrentTransportState>"),
            "GetCurrentTransportActions" => soap("<Actions>Play, Stop,Pause,Next</Actions>"),
            _ => soap(""),
        })
    });
    let r = room(1);
    assert!(c.volume(&r, 101, false).is_err());
    c.volume(&r, 35, false).unwrap();
    c.mute(&r, true, false).unwrap();
    c.volume(&r, 30, true).unwrap();
    c.mute(&r, true, true).unwrap();
    let sent = log.take();
    assert_eq!(
        actions(&sent),
        [
            "SetVolume",
            "SetMute",
            "GetZoneGroupState",
            "SnapshotGroupVolume",
            "SetGroupVolume",
            "SetGroupMute"
        ]
    );
    assert_eq!(
        arguments(&sent[0]),
        ["InstanceID", "Channel", "DesiredVolume"]
    );
    assert_eq!(
        arguments(&sent[1]),
        ["InstanceID", "Channel", "DesiredMute"]
    );
    assert!(sent[..3].iter().all(|q| q.ip == ip(1)));
    assert!(sent[3..].iter().all(|q| q.ip == ip(2)));
    assert_eq!(arguments(&sent[4]), ["InstanceID", "DesiredVolume"]);
    assert_eq!(arguments(&sent[5]), ["InstanceID", "DesiredMute"]);
    assert!(sent[0].body.contains("<DesiredVolume>35</DesiredVolume>"));
    assert!(sent[4].body.contains("<DesiredVolume>30</DesiredVolume>"));
    assert!(sent[1].body.contains("<DesiredMute>1</DesiredMute>"));
    let state = c.state(&r).unwrap();
    assert_eq!(state.number, 7);
    assert_eq!(state.position, Some(90));
    assert_eq!(state.duration, Some(240));
    assert_eq!(
        state.room,
        Level {
            volume: 12,
            muted: true
        }
    );
    assert_eq!(
        state.group,
        Level {
            volume: 40,
            muted: true
        }
    );
    assert_eq!(state.room.displayed(), 0);
    assert_eq!(state.toggle_action(), Transport::Pause);
    assert!(state.supports("Stop"));
    assert!(state.supports("Next"));
    assert!(!state.supports("Prev"));
    assert_eq!(
        state.summary.track,
        Track {
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            art: "/art".into()
        }
    );
    let sent = log.take();
    assert_eq!(sent.len(), 7);
    for q in sent {
        assert_eq!(
            q.ip,
            if matches!(q.action, "GetVolume" | "GetMute") {
                ip(1)
            } else {
                ip(2)
            }
        );
    }
    assert_eq!(c.summary(&room(2)).unwrap(), state.summary);
    assert_eq!(log.take().len(), 2);
    assert_eq!(c.level(&r).unwrap(), state.room);
    assert_eq!(log.take().len(), 2);
    c.interrupt = || true;
    assert_eq!(c.state(&r), Err(Error::Preempted));
    assert_eq!(actions(&log.take()), ["GetPositionInfo"]);
}

#[test]
fn stream_and_external_inputs() {
    for (source, name) in [
        ("x-sonos-htastream:x", "TV"),
        ("x-rincon-stream:x", "Line-In"),
        ("http://radio", ""),
    ] {
        let mut c = Client::new(|q| {
            Ok(match q.action {
                "GetZoneGroupState" => topology(&[1]),
                "GetPositionInfo" => soap(&format!(
                    "<TrackURI>{source}</TrackURI><TrackMetaData>NOT_IMPLEMENTED</TrackMetaData><RelTime>0:01:30</RelTime><TrackDuration>0:00:00</TrackDuration>"
                )),
                "GetVolume" | "GetGroupVolume" => soap("<CurrentVolume>20</CurrentVolume>"),
                _ => soap(""),
            })
        });
        let s = c.state(&room(1)).unwrap();
        assert_eq!(s.number, 0);
        assert_eq!(s.duration, None);
        assert_eq!(s.position, None);
        assert_eq!(s.summary.track.title, name);
        assert_eq!(s.summary, c.summary(&room(1)).unwrap());
    }
}

// Each simulated speaker reports the current grouping after every command.
#[test]
fn grouping_keeps_existing_members_and_validates_before_applying() {
    let members = Cell::new([1, 1, 3, 4]);
    let writes = RefCell::new(Vec::new());
    let mut c = Client::new(|q| {
        let mut g = members.get();
        if q.action == "GetZoneGroupState" {
            return Ok(topology(&g));
        }
        let n = q.ip.octets()[3];
        let target = match q.action {
            "BecomeCoordinatorOfStandaloneGroup" => n,
            "SetAVTransportURI" => q.body.split_once("x-rincon:R").unwrap().1.as_bytes()[0] - b'0',
            _ => panic!("unexpected {:?}", q),
        };
        writes.borrow_mut().push((n, target));
        g[n as usize - 1] = target;
        members.set(g);
        Ok(soap(""))
    });
    c.join(&room(3), &room(2)).unwrap();
    c.join(&room(1), &room(2)).unwrap();
    assert_eq!(writes.take(), [(3, 1)]);
    c.leave(&room(3)).unwrap();
    assert_eq!(writes.take(), [(3, 3)]);
    let ids = |ns: &[u8]| ns.iter().map(|n| room(*n).id).collect::<Vec<_>>();
    c.apply_area(ip(1), &ids(&[2, 4])).unwrap();
    assert_eq!(writes.take(), [(2, 2), (4, 2)]);
    assert_eq!(members.get(), [1, 2, 3, 2]);
    c.apply_area(ip(1), &ids(&[4, 2, 3, 2])).unwrap();
    assert_eq!(writes.take(), [(3, 2)]);
    assert_eq!(members.get(), [1, 2, 2, 2]);
    assert!(c.apply_area(ip(1), &ids(&[2, 5])).is_err());
    assert!(c.apply_area(ip(1), &[]).is_err());
    assert!(writes.take().is_empty());
}
#[test]
fn area_split_does_not_rejoin_the_old_coordinator() {
    let writes = RefCell::new(Vec::new());
    let mut c = Client::new(|q| {
        // Topology may still describe the old group after the split succeeds.
        if q.action == "GetZoneGroupState" {
            return Ok(topology(&[1, 1, 3, 4]));
        }
        match q.action {
            "BecomeCoordinatorOfStandaloneGroup" => assert_eq!(q.ip, ip(2)),
            "SetAVTransportURI" => assert!(q.body.contains("<CurrentURI>x-rincon:R2</CurrentURI>")),
            _ => panic!("unexpected action {}", q.action),
        }
        writes.borrow_mut().push(q.ip);
        Ok(soap(""))
    });
    c.apply_area(ip(1), &[room(2).id, room(3).id, room(4).id])
        .unwrap();
    assert_eq!(writes.take(), [ip(2), ip(3), ip(4)]);
}
#[test]
fn leave_delegates_only_when_needed() {
    for result in ["ok", "rejected", "timeout"] {
        let writes = RefCell::new(Vec::new());
        let mut c =
            Client::new(|q| {
                if q.action == "GetZoneGroupState" {
                    return Ok(topology(&[1, 1, 3]));
                }
                writes.borrow_mut().push(q.action);
                if q.action == "DelegateGroupCoordinationTo" {
                    assert_eq!(q.ip, ip(1));
                    assert!(q.body.contains(
                        "<NewCoordinator>R2</NewCoordinator><RejoinGroup>0</RejoinGroup>"
                    ));
                    if result == "rejected" {
                        return Ok(soap("<x/>").replace("u:Response", "u:Fault"));
                    }
                    if result == "timeout" {
                        return Err("Transport timeout".into());
                    }
                }
                Ok(soap(""))
            });
        c.leave(&room(3)).unwrap();
        assert!(writes.take().is_empty());
        c.leave(&room(2)).unwrap();
        assert_eq!(writes.take(), ["BecomeCoordinatorOfStandaloneGroup"]);
        assert_eq!(c.leave(&room(1)).is_err(), result == "timeout");
        if result == "rejected" {
            assert_eq!(
                writes.take(),
                [
                    "DelegateGroupCoordinationTo",
                    "BecomeCoordinatorOfStandaloneGroup"
                ]
            )
        } else {
            assert_eq!(writes.take(), ["DelegateGroupCoordinationTo"])
        }
    }
}
#[test]
fn no_replay_after_uncertain_write() {
    let log = RefCell::new(Vec::new());
    let mut c = Client::new(|q| {
        log.borrow_mut().push(q.action);
        match q.action {
            "GetZoneGroupState" => Ok(topology(&[1])),
            "ListAvailableServices" => Ok(services()),
            "Browse" => Ok(page(
                &item("track?sid=3", &metadata("775", "musicTrack")),
                1,
                1,
                1,
            )),
            "RemoveAllTracksFromQueue" => Ok(soap("")),
            "AddURIToQueue" => Err("Connection lost".into()),
            _ => panic!("unexpected {:?}", q),
        }
    });
    let f = c.favorites(ip(1)).unwrap();
    assert!(c.play_favorite(&room(1), &f[0]).is_err());
    assert_eq!(
        &log.borrow()[3..],
        ["RemoveAllTracksFromQueue", "AddURIToQueue"]
    );
}
#[test]
fn reject_inconsistent_pages_before_publication() {
    for (first, second) in [
        (page("<DIDL-Lite/>", 1, 1, 9), None),
        (page("<DIDL-Lite><item/></DIDL-Lite>", 1, 0, 9), None),
        (
            page("<DIDL-Lite><item/></DIDL-Lite>", 1, 2, 9),
            Some(page("<DIDL-Lite><container/></DIDL-Lite>", 1, 3, 9)),
        ),
    ] {
        let mut pages = Some(first).into_iter().chain(second);
        let mut client = Client::new(|q| {
            Ok(if q.action == "ListAvailableServices" {
                services()
            } else {
                pages.next().unwrap()
            })
        });
        assert!(client.favorites(ip(1)).is_err());
    }
    let mut client = Client::new(|q| {
        Ok(if q.action == "GetZoneGroupState" {
            topology(&[1])
        } else {
            page("<DIDL-Lite/>", 1, 2, 9)
        })
    });
    assert!(client.queue(&room(1), 0, 50).is_err());
    let mut client = Client::new(|_| Ok(topology(&[])));
    assert!(client.rooms(ip(1)).is_err());
}

#[test]
fn filtered_favorites_still_advance_the_page() {
    let mut client = Client::new(|q| {
        Ok(match q.action {
            "ListAvailableServices" => services(),
            "Browse" if q.body.contains("<StartingIndex>2</StartingIndex>") => {
                page(&item("uri?sid=3", &metadata("775", "musicTrack")), 1, 3, 2)
            }
            "Browse" => page("<DIDL-Lite><item/><container/></DIDL-Lite>", 2, 3, 2),
            _ => unreachable!(),
        })
    });
    assert_eq!(client.favorites(ip(1)).unwrap().len(), 1);
}
