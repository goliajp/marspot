use super::Want;

#[test]
fn remote_settings_default_to_off_on_loopback() {
    assert_eq!(Want::parse(""), Want { enabled: false, listen: "127.0.0.1:0".into() });
    let w = Want::parse("remote_enabled = true # on\nremote_listen = \"127.0.0.1:4500\"\ncontrol_enabled = false\n");
    assert_eq!(w, Want { enabled: true, listen: "127.0.0.1:4500".into() });
    assert!(!Want::parse("remote_enabled = nope\n").enabled);
    assert_eq!(Want::parse("remote_listen = \"\"\n").listen, "127.0.0.1:0", "an empty address keeps the default");
}

#[test]
fn only_the_running_process_is_the_remote_one() {
    assert!(!super::is_remote(0));
    assert!(!super::is_remote(-1));
    assert!(!super::is_remote(std::process::id() as i32));
}
