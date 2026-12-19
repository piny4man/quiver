use std::net::{Ipv4Addr, TcpListener};
use std::sync::Arc;
use std::time::Duration;

use iroh::RelayMode;
use quiver_sync::{RelayTestError, relay_mode, test_relay};
use url::Url;

mod common;

use common::{TOKEN, relay_server};

const TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn no_relay_means_no_relay_at_all() {
    assert!(matches!(relay_mode(None, None), RelayMode::Disabled));
}

#[test]
fn a_relay_is_the_only_one_used_and_carries_its_token() {
    let url = Url::parse("https://relay.example.com").unwrap();

    let RelayMode::Custom(map) = relay_mode(Some(&url), Some(TOKEN.into())) else {
        panic!("expected a custom relay map");
    };

    let configs: Vec<Arc<iroh::RelayConfig>> = map.relays();
    assert_eq!(configs.len(), 1);
    assert_eq!(configs[0].url.as_str(), "https://relay.example.com/");
    assert_eq!(configs[0].auth_token.as_deref(), Some(TOKEN));
    assert!(
        configs[0].quic.is_none(),
        "QUIC address discovery stays off"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_right_token_connects() {
    let (_server, url) = relay_server().await;

    let elapsed = test_relay(&url, Some(TOKEN.into()), TIMEOUT).await;

    assert!(elapsed.is_ok(), "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_or_missing_token_is_denied() {
    let (_server, url) = relay_server().await;

    let wrong = test_relay(&url, Some("nope".into()), TIMEOUT).await;
    let missing = test_relay(&url, None, TIMEOUT).await;

    assert!(matches!(wrong, Err(RelayTestError::Denied(_))), "{wrong:?}");
    assert!(
        matches!(missing, Err(RelayTestError::Denied(_))),
        "{missing:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_listening_is_unreachable() {
    let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let url = Url::parse(&format!("http://127.0.0.1:{port}")).unwrap();

    let result = test_relay(&url, None, Duration::from_secs(2)).await;

    assert!(
        matches!(result, Err(RelayTestError::Unreachable(Some(_)))),
        "says why: {result:?}"
    );
}
