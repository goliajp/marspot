//! The gate's rules, case by case.

use super::*;
use std::net::SocketAddr;
use std::time::Duration;

fn peer(addr: &str, fwd: Option<&str>, origin: Option<&str>) -> Peer {
    let mut p = Peer::default();
    p.addr = Some(addr.parse().unwrap());
    p.origin = origin.map(String::from);
    p.forwarded_for = fwd.map(String::from);
    p
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

#[test]
fn a_source_is_the_address_a_local_front_end_saw_or_else_the_peer() {
    let src = |a: &str, f: Option<&str>| source(&peer(a, f, None));
    assert_eq!(
        src("203.0.113.5:9", Some("198.51.100.1")),
        Ok(ip("203.0.113.5")),
        "a remote peer's header is ignored"
    );
    assert_eq!(
        src("127.0.0.1:9", Some("10.0.0.1, 198.51.100.7")),
        Ok(ip("198.51.100.7"))
    );
    assert_eq!(
        src("127.0.0.1:9", None),
        Ok(ip("127.0.0.1")),
        "a local caller with no front end"
    );
    assert_eq!(
        src("[2001:db8:1:2:3:4:5:6]:9", None),
        Ok(ip("2001:db8:1:2::")),
        "a /64"
    );
    assert_eq!(src("[::ffff:192.0.2.9]:9", None), Ok(ip("192.0.2.9")));
}

/// A front end that adds its own line leaves the client's forged
/// line first; grpcx joins the lines in order, so the last entry
/// is the one the front end added.
#[test]
fn the_front_ends_line_wins_over_a_forged_one_before_it() {
    let joined = "1.2.3.4, 198.51.100.7";
    assert_eq!(
        source(&peer("127.0.0.1:9", Some(joined), None)),
        Ok(ip("198.51.100.7"))
    );
}

#[test]
fn a_front_end_on_a_v6_listener_is_still_local() {
    assert_eq!(
        source(&peer("[::ffff:127.0.0.1]:9", Some("198.51.100.7"), None)),
        Ok(ip("198.51.100.7"))
    );
    assert_eq!(
        source(&peer("[::1]:9", Some("2001:db8:9:9:1::1"), None)),
        Ok(ip("2001:db8:9:9::"))
    );
}

#[test]
fn a_forwarded_entry_with_a_port_or_in_brackets_is_read_and_junk_is_refused() {
    let src = |f: &str| source(&peer("127.0.0.1:9", Some(f), None));
    assert_eq!(src("198.51.100.7:443"), Ok(ip("198.51.100.7")));
    assert_eq!(src("[2001:db8:1:2::5]:443"), Ok(ip("2001:db8:1:2::")));
    assert_eq!(src("[2001:db8:1:2::5]"), Ok(ip("2001:db8:1:2::")));
    assert_eq!(src("198.51.100.7, [2001:db8:1:3::5]"), Ok(ip("2001:db8:1:3::")));
    assert_eq!(src("::ffff:192.0.2.9"), Ok(ip("192.0.2.9")));
    for junk in ["junk", "198.51.100.7, unknown", "", "1.2.3.4, ", "[198.51.100.7]", "[2001:db8::1", "2001:db8::1]"] {
        assert_eq!(src(junk), Err(Refused::Forwarded), "{junk:?}");
    }
}

#[test]
fn only_allowed_pages_and_non_browsers_get_in() {
    let g = Gate::default();
    assert_eq!(g.origin(&peer("192.0.2.1:1", None, None)), Ok(()));
    assert_eq!(
        g.origin(&peer("192.0.2.1:1", None, Some(WEB_ORIGIN))),
        Ok(())
    );
    assert_eq!(
        g.origin(&peer("192.0.2.1:1", None, Some("https://evil.example"))),
        Err(Refused::Origin)
    );
}

#[test]
fn a_source_opens_thirty_calls_a_minute() {
    let g = Gate::default();
    let (a, b) = ("192.0.2.1".parse().unwrap(), "192.0.2.2".parse().unwrap());
    let t = Instant::now();
    for _ in 0..30 {
        assert_eq!(g.call(a, t), Ok(()));
    }
    assert_eq!(g.call(a, t), Err(Refused::Rate));
    assert_eq!(g.call(b, t), Ok(()), "another source is not held back");
    assert_eq!(
        g.call(a, t + Duration::from_secs(2)),
        Ok(()),
        "one more after two seconds"
    );
    assert_eq!(g.call(a, t + Duration::from_secs(2)), Err(Refused::Rate));
}

#[test]
fn a_source_holds_its_share_and_gets_it_back() {
    let g = Gate::default();
    let a = "192.0.2.1".parse().unwrap();
    let held: Vec<_> = (0..ROUTES_PER_SOURCE)
        .map(|_| g.route(a).unwrap())
        .collect();
    assert_eq!(g.route(a).err(), Some(Refused::Share));
    let waiting: Vec<_> = (0..PENDING_PER_SOURCE)
        .map(|_| g.pending(a).unwrap())
        .collect();
    assert_eq!(g.pending(a).err(), Some(Refused::Share));
    drop(held);
    drop(waiting);
    assert!(g.route(a).is_ok() && g.pending(a).is_ok());
}

#[test]
fn shares_are_read_from_three_or_five_numbers() {
    let three = Shares { calls_per_minute: 600.0, routes: 64, pending: 256, ..Shares::default() };
    assert_eq!(Shares::parse("600:64:256"), Some(three));
    let five = Shares { connections: 4096, handshakes_per_minute: 9000.0, ..three };
    assert_eq!(Shares::parse("600:64:256:4096:9000"), Some(five));
    for bad in ["", "1:2", "1:2:3:4", "0:1:1", "x:1:1", "1:2:3:4:0", "1:2:3:4:5:6"] {
        assert_eq!(Shares::parse(bad), None, "{bad}");
    }
}

#[test]
fn a_full_table_drops_the_sources_that_hold_nothing() {
    let g = Gate::default();
    let t = Instant::now();
    let held = g.route("10.0.0.1".parse().unwrap()).unwrap();
    // the holder and MAX_SOURCES - 1 others fill the table
    for i in 1..MAX_SOURCES as u32 {
        g.call(IpAddr::from((0x0b00_0000 + i).to_be_bytes()), t)
            .unwrap();
    }
    assert_eq!(g.sources(), MAX_SOURCES);
    g.call("192.0.2.1".parse().unwrap(), t).unwrap();
    assert_eq!(g.sources(), 2, "the holder and the newcomer");
    drop(held);
}

#[test]
fn a_table_full_of_holders_refuses_a_new_source() {
    let g = Gate::default();
    let t = Instant::now();
    let held: Vec<_> = (0..MAX_SOURCES as u32)
        .map(|i| {
            g.route(IpAddr::from((0x0b00_0000 + i).to_be_bytes()))
                .unwrap()
        })
        .collect();
    let new = ip("192.0.2.1");
    assert_eq!(g.call(new, t), Err(Refused::Full));
    assert_eq!(g.route(new).err(), Some(Refused::Full));
    assert_eq!(g.sources(), MAX_SOURCES);
    let known = IpAddr::from(0x0b00_0000u32.to_be_bytes());
    assert_eq!(g.call(known, t), Ok(()), "a known source still gets in");
    drop(held);
    assert_eq!(g.call(new, t), Ok(()), "room once the holders leave");
}

fn sock(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

#[test]
fn a_source_holds_its_connections_and_gets_them_back() {
    // a handshake rate that does not get in the way
    let g = Gate::new(vec![], Shares { handshakes_per_minute: 1000.0, ..Shares::default() });
    let t = Instant::now();
    let open: Vec<_> = (0..CONNECTIONS_PER_SOURCE as u16).map(|p| g.connection(Via::Tcp, sock(&format!("192.0.2.1:{}", 1000 + p)), t).unwrap()).collect();
    assert_eq!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t).err(), Some(Refused::Connections));
    assert!(g.connection(Via::Tcp, sock("192.0.2.2:9"), t).is_ok(), "another source is not held back");
    drop(open);
    assert_eq!(g.connections(), 0);
    assert!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t).is_ok(), "room once they closed");
}

#[test]
fn a_v6_source_counts_its_connections_by_its_64() {
    let shares = Shares { connections: 2, ..Shares::default() };
    let g = Gate::new(vec![], shares);
    let t = Instant::now();
    let _a = g.connection(Via::Tcp, sock("[2001:db8:1:2::1]:9"), t).unwrap();
    let _b = g.connection(Via::Tcp, sock("[2001:db8:1:2:ffff::9]:9"), t).unwrap();
    assert_eq!(g.connection(Via::Tcp, sock("[2001:db8:1:2::77]:9"), t).err(), Some(Refused::Connections));
    assert!(g.connection(Via::Tcp, sock("[2001:db8:1:3::1]:9"), t).is_ok(), "the next /64 is another source");
}

#[test]
fn a_source_starts_sixty_handshakes_a_minute() {
    let g = Gate::default();
    let t = Instant::now();
    for _ in 0..HANDSHAKES_PER_MINUTE as usize {
        // each connection closes at once: only the rate holds it back
        drop(g.connection(Via::Tcp, sock("192.0.2.1:9"), t).unwrap());
    }
    assert_eq!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t).err(), Some(Refused::Handshakes));
    assert!(g.connection(Via::Tcp, sock("192.0.2.2:9"), t).is_ok(), "another source is not held back");
    assert!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t + Duration::from_secs(1)).is_ok(), "one more a second later");
    assert_eq!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t + Duration::from_secs(1)).err(), Some(Refused::Handshakes));
}

#[test]
fn handshakes_and_calls_are_separate_rates() {
    let g = Gate::default();
    let (a, t) = (ip("192.0.2.1"), Instant::now());
    for _ in 0..CALLS_PER_MINUTE as usize {
        g.call(a, t).unwrap();
    }
    assert!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t).is_ok());
}

#[test]
fn the_front_end_counts_toward_no_source_and_has_a_cap_of_its_own() {
    let g = Gate::default();
    let t = Instant::now();
    let local = ["127.0.0.1:9", "[::1]:9", "[::ffff:127.0.0.1]:9"];
    let mut held: Vec<_> = (0..FRONT_END_CONNECTIONS).map(|i| g.connection(Via::Tcp, sock(local[i % 3]), t).unwrap()).collect();
    assert_eq!(g.sources(), 0, "no source entry for the front end");
    assert_eq!((g.connections(), g.front_end_connections()), (FRONT_END_CONNECTIONS, FRONT_END_CONNECTIONS));
    for a in local {
        assert_eq!(g.connection(Via::Tcp, sock(a), t).err(), Some(Refused::Connections));
    }
    let remote = g.connection(Via::Tcp, sock("192.0.2.1:9"), t).unwrap();
    assert_eq!((g.connections(), g.holders()), (FRONT_END_CONNECTIONS + 1, 1), "other sources still get in");
    held.pop();
    held.push(g.connection(Via::Tcp, sock("127.0.0.1:9"), t).unwrap());
    drop(held);
    assert_eq!((g.connections(), g.front_end_connections()), (1, 0));
    drop(remote);
    assert_eq!((g.connections(), g.holders()), (0, 0));
}

#[test]
fn past_the_global_cap_every_connection_is_refused_until_one_closes() {
    let g = Gate::default();
    let t = Instant::now();
    let remote = |i: usize| SocketAddr::from(((0x0b00_0000 + i as u32).to_be_bytes(), 9));
    let mut held: Vec<_> = (0..MAX_CONNECTIONS).map(|i| g.connection(Via::Tcp, remote(i % (MAX_SOURCES - 1)), t).unwrap()).collect();
    let sources = g.sources();
    assert_eq!(g.connection(Via::Tcp, sock("127.0.0.1:9"), t).err(), Some(Refused::Connections));
    assert_eq!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t).err(), Some(Refused::Connections));
    assert_eq!(g.sources(), sources, "a refusal at the global cap tracks no source");
    held.pop();
    assert!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t).is_ok());
}

#[test]
fn a_source_with_an_open_connection_is_kept_when_the_table_is_full() {
    let shares = Shares { handshakes_per_minute: 1.0, ..Shares::default() };
    let g = Gate::new(vec![], shares);
    let t = Instant::now();
    let conn = g.connection(Via::Tcp, sock("10.0.0.1:9"), t).unwrap();
    for i in 1..MAX_SOURCES as u32 {
        g.call(IpAddr::from((0x0b00_0000 + i).to_be_bytes()), t).unwrap();
    }
    assert_eq!((g.sources(), g.sources_peak()), (MAX_SOURCES, MAX_SOURCES));
    g.call(ip("192.0.2.1"), t).unwrap();
    assert_eq!(g.sources(), 2, "the holder and the newcomer");
    // the holder kept its spent handshake rate
    assert_eq!(g.connection(Via::Tcp, sock("10.0.0.1:9"), t).err(), Some(Refused::Handshakes));
    drop(conn);
    assert_eq!(g.sources_peak(), MAX_SOURCES, "never more than the cap");
}

#[test]
fn a_table_full_of_connection_holders_refuses_a_new_source_and_frees_up_as_they_close() {
    let g = Gate::default();
    let t = Instant::now();
    // half the table holds a connection, half a route
    let half = MAX_SOURCES as u32 / 2;
    let conns: Vec<_> = (0..half).map(|i| g.connection(Via::Tcp, SocketAddr::from(((0x0b00_0000 + i).to_be_bytes(), 9)), t).unwrap()).collect();
    let routes: Vec<_> = (half..2 * half).map(|i| g.route(IpAddr::from((0x0b00_0000 + i).to_be_bytes())).unwrap()).collect();
    assert_eq!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t).err(), Some(Refused::Full));
    assert_eq!(g.call(ip("192.0.2.1"), t), Err(Refused::Full));
    assert_eq!(g.connections(), half as usize, "a refused connection is not counted");
    drop(conns);
    drop(routes);
    assert!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t).is_ok());
    assert_eq!(g.sources_peak(), MAX_SOURCES);
}

#[test]
fn quic_has_a_cap_of_its_own_that_leaves_room_for_the_others() {
    let g = Gate::default();
    let t = Instant::now();
    let remote = |i: usize| SocketAddr::from(((0x0b00_0000 + i as u32).to_be_bytes(), 9));
    let mut held: Vec<_> = (0..QUIC_CONNECTIONS).map(|i| g.connection(Via::Quic, remote(i), t).unwrap()).collect();
    assert_eq!((g.connections(), g.quic_connections(), g.front_end_connections()), (QUIC_CONNECTIONS, QUIC_CONNECTIONS, 0));
    let sources = g.sources();
    for a in ["192.0.2.1:9", "127.0.0.1:9"] {
        assert_eq!(g.connection(Via::Quic, sock(a), t).err(), Some(Refused::Connections));
    }
    assert_eq!(g.sources(), sources, "a refusal at the cap tracks no source");
    let front: Vec<_> = (0..FRONT_END_CONNECTIONS).map(|_| g.connection(Via::Tcp, sock("127.0.0.1:9"), t).unwrap()).collect();
    let studio = g.connection(Via::Tcp, sock("192.0.2.1:9"), t).unwrap();
    held.pop();
    held.push(g.connection(Via::Quic, sock("192.0.2.2:9"), t).unwrap());
    drop(held);
    assert_eq!((g.connections(), g.quic_connections()), (FRONT_END_CONNECTIONS + 1, 0));
    drop((front, studio));
    assert_eq!((g.connections(), g.front_end_connections(), g.holders()), (0, 0, 0));
}

#[test]
fn a_sources_connections_over_tcp_and_quic_are_one_share() {
    let g = Gate::new(vec![], Shares { connections: 2, ..Shares::default() });
    let t = Instant::now();
    let _tcp = g.connection(Via::Tcp, sock("192.0.2.1:9"), t).unwrap();
    let quic = g.connection(Via::Quic, sock("192.0.2.1:9"), t).unwrap();
    for via in [Via::Tcp, Via::Quic] {
        assert_eq!(g.connection(via, sock("192.0.2.1:9"), t).err(), Some(Refused::Connections));
    }
    drop(quic);
    assert!(g.connection(Via::Tcp, sock("192.0.2.1:9"), t).is_ok());
}
