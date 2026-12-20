use quiver_core::{LaunchSettings, Store};

#[tokio::test]
async fn xdg_open_fallback_is_off_by_default() {
    let store = Store::open_in_memory().await.unwrap();

    let settings = store.launch_settings().await.unwrap();

    assert_eq!(
        settings,
        LaunchSettings {
            xdg_open_fallback: false
        }
    );
}

#[tokio::test]
async fn saved_launch_settings_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quiver.db");
    let wanted = LaunchSettings {
        xdg_open_fallback: true,
    };

    {
        let store = Store::open(&path).await.unwrap();
        store.set_launch_settings(&wanted).await.unwrap();
    }

    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.launch_settings().await.unwrap(), wanted);
}

#[tokio::test]
async fn the_fallback_can_be_turned_off_again() {
    let store = Store::open_in_memory().await.unwrap();
    store
        .set_launch_settings(&LaunchSettings {
            xdg_open_fallback: true,
        })
        .await
        .unwrap();

    store
        .set_launch_settings(&LaunchSettings::default())
        .await
        .unwrap();

    assert_eq!(
        store.launch_settings().await.unwrap(),
        LaunchSettings::default()
    );
}
