//! Launcher policy tests use explicit options, without mutating process-wide environment.

use std::net::TcpListener;

use super::{spawn_net_with_policy, world_address, LoginRequest};

#[test]
fn keldurn_world_relay_is_session_only_and_blank_uses_the_realm() {
    let realm = "realm.example:8085";
    assert_eq!(world_address(realm, None), realm);
    assert_eq!(world_address(realm, Some("")), realm);
    assert_eq!(world_address(realm, Some("  ")), realm);
    assert_eq!(
        world_address(realm, Some("127.0.0.1:49152")),
        "127.0.0.1:49152"
    );
    assert_eq!(world_address(realm, Some(" [::1]:49152 ")), "[::1]:49152");
    assert_eq!(realm, "realm.example:8085");
}

#[test]
fn keldurn_offline_has_no_login_consumer_even_with_a_requested_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("local test listener");
    listener.set_nonblocking(true).unwrap();
    let handles = spawn_net_with_policy(true, true);
    assert!(handles.offline);
    assert!(
        handles
            .login
            .send(LoginRequest {
                user: "FAKE".into(),
                pass: "FAKE".into(),
                host: listener.local_addr().unwrap().to_string(),
                locale: benilla_protocol::auth::LOCALE_TAG_EN_US,
                generation: 0,
            })
            .is_err(),
        "offline UI requests have no network thread to receive them"
    );
    assert!(matches!(
        handles.events.try_recv(),
        Err(crossbeam_channel::TryRecvError::Disconnected)
    ));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn capture_mode_still_has_no_network_without_the_keldurn_flag() {
    let handles = spawn_net_with_policy(false, false);
    assert!(handles.offline);
    assert!(matches!(
        handles.events.try_recv(),
        Err(crossbeam_channel::TryRecvError::Disconnected)
    ));
}
