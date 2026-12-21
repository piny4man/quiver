use quiver_core::{Error, Store, SyncSettings};
use url::Url;

fn relay(url: &str) -> Option<Url> {
    Some(Url::parse(url).unwrap())
}

#[tokio::test]
async fn sync_is_off_with_no_relay_by_default() {
    let store = Store::open_in_memory().await.unwrap();

    let settings = store.sync_settings().await.unwrap();

    assert_eq!(
        settings,
        SyncSettings {
            enabled: false,
            relay: None,
            queue: None,
        }
    );
}

#[tokio::test]
async fn saved_settings_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quiver.db");
    let wanted = SyncSettings {
        enabled: true,
        relay: relay("https://relay.example.com/"),
        queue: None,
    };

    {
        let store = Store::open(&path).await.unwrap();
        store.set_sync_settings(&wanted).await.unwrap();
    }

    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.sync_settings().await.unwrap(), wanted);
}

#[tokio::test]
async fn saving_again_replaces_and_can_clear_the_relay() {
    let store = Store::open_in_memory().await.unwrap();
    let first = SyncSettings {
        enabled: true,
        relay: relay("https://a.example.com/"),
        queue: None,
    };
    let second = SyncSettings {
        enabled: false,
        relay: None,
        queue: None,
    };

    store.set_sync_settings(&first).await.unwrap();
    store.set_sync_settings(&second).await.unwrap();

    assert_eq!(store.sync_settings().await.unwrap(), second);
}

#[tokio::test]
async fn relay_must_be_http_or_https() {
    let store = Store::open_in_memory().await.unwrap();
    let saved = SyncSettings {
        enabled: true,
        relay: relay("https://ok.example.com/"),
        queue: None,
    };
    store.set_sync_settings(&saved).await.unwrap();

    let bad = SyncSettings {
        enabled: true,
        relay: relay("ftp://relay.example.com/"),
        queue: None,
    };
    let result = store.set_sync_settings(&bad).await;

    assert!(matches!(result, Err(Error::RelayScheme)), "{result:?}");
    assert_eq!(
        store.sync_settings().await.unwrap(),
        saved,
        "a rejected save changes nothing"
    );
}
