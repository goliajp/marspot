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
