use super::Want;

#[test]
fn remote_settings_default_to_off_with_no_relay_and_no_listener() {
    assert_eq!(Want::parse(""), Want { enabled: false, relay: None, relay_ca: None, listen: None, origins: vec![] });
    let w = Want::parse("remote_enabled = true # on\nremote_relay = \"relay.example:443\"\nremote_listen = \"127.0.0.1:4500\"\ncontrol_enabled = false\nremote_origins = \"https://a.example, https://b.example\"\n");
    let origins = vec!["https://a.example".into(), "https://b.example".into()];
    assert_eq!(w, Want { enabled: true, relay: Some("relay.example:443".into()), relay_ca: None, listen: Some("127.0.0.1:4500".into()), origins });
    assert_eq!(w.token(), "relay.example:443|127.0.0.1:4500|https://a.example,https://b.example");
    let tls = Want::parse("remote_relay = \"wss://relay.example\"\nremote_relay_ca = \"/tmp/relay.pem\"\n");
    assert_eq!(tls.relay_ca.as_deref(), Some("/tmp/relay.pem"));
    assert_eq!(tls.token(), "wss://relay.example|||/tmp/relay.pem", "a pinned certificate is part of the settings");
    assert!(!Want::parse("remote_enabled = nope\n").enabled);
    assert_eq!(Want::parse("remote_listen = \"\"\n").listen, None, "an empty address listens nowhere");
}

#[test]
fn only_the_running_process_is_the_remote_one() {
    assert!(!super::is_remote(0));
    assert!(!super::is_remote(-1));
    assert!(!super::is_remote(std::process::id() as i32));
}

#[test]
fn only_loopback_addresses_are_listened_on() {
    for ok in ["127.0.0.1:0", "127.0.0.2:4500", "[::1]:4500", "localhost:4500"] {
        assert!(super::loopback(ok), "{ok}");
    }
    for no in ["0.0.0.0:4500", "192.168.1.2:4500", "[::]:4500", "example.com:4500", "4500"] {
        assert!(!super::loopback(no), "{no}");
    }
}

#[test]
fn a_previous_process_is_kept_only_with_the_same_settings() {
    let w = Want::parse("remote_enabled = true\n");
    let line = format!("42 7 9 11 {}\n", w.token());
    assert_eq!(super::process::parse_pid_file(&line), Some((42, 7, 9, 11, w.token())));
    let moved = Want::parse("remote_enabled = true\nremote_listen = \"127.0.0.1:4600\"\n");
    assert_ne!(moved.token(), w.token());
    assert_eq!(super::process::parse_pid_file("42 7 9 11\n").map(|p| p.4), Some(String::new()), "an older pid file names no settings");
}

/// An update from a release before marspot-remote leaves it out: the
/// pass made once it is in place starts it, under the same path and the
/// same settings, and a further pass leaves it running.
#[test]
fn a_program_that_was_missing_is_started_once_it_is_there() {
    use super::{Config, Supervisor};
    let d = marspot_term::test_env::TempDir::new("remote-missing");
    let cfg = || Config {
        program: d.join("marspot-remote"),
        dir: d.join("remote"),
        control: d.join("control.sock"),
        log: d.join("remote.log"),
        want: Want::parse("remote_enabled = true\n"),
    };
    let started = || std::fs::read_to_string(d.join("started")).unwrap_or_default().lines().count();
    let mut sup = Supervisor { run: None, previous_looked: false };
    sup.apply(cfg());
    sup.apply(cfg());
    // its thread looks for the program when it gets to run: had it not yet,
    // it would start what is put there below, to be ended for the next pass
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !sup.run.as_ref().unwrap().thread.is_finished() {
        assert!(std::time::Instant::now() < until, "never gave up on the missing program");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(started(), 0);
    let part = d.join("part");
    std::fs::write(&part, format!("#!/bin/sh\necho up >> '{}'\nexec sleep 60\n", d.join("started").display())).unwrap();
    std::fs::set_permissions(&part, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::rename(&part, d.join("marspot-remote")).unwrap();
    sup.apply(cfg());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while started() == 0 {
        assert!(std::time::Instant::now() < until, "never started");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    sup.apply(cfg());
    let mut off = cfg();
    off.want.enabled = false;
    sup.apply(off);
    assert_eq!(started(), 1, "the same settings left it running, and it was ended once");
    assert!(sup.run.is_none() && !d.join("remote/remote.pid").exists());
}
