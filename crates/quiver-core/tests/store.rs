use quiver_core::{BrowserKind, Error, LaunchTarget, NewTabSet, Store, TabEntry};
use url::Url;
use uuid::Uuid;

fn tab(url: &str) -> TabEntry {
    TabEntry::new(Url::parse(url).unwrap())
}

fn new_set(name: &str, urls: &[&str]) -> NewTabSet {
    NewTabSet {
        name: name.to_owned(),
        tabs: urls.iter().map(|u| tab(u)).collect(),
        ..Default::default()
    }
}

#[tokio::test]
async fn create_stamps_set_and_numbers_tabs_in_order() {
    let store = Store::open_in_memory().await.unwrap();

    let set = store
        .create(new_set(
            "Operations",
            &[
                "https://a.example/",
                "https://b.example/",
                "https://c.example/",
            ],
        ))
        .await
        .unwrap();

    assert_eq!(set.id.get_version_num(), 7);
    assert_eq!(set.updated_by, store.device_id());
    assert!(!set.deleted);
    let positions: Vec<u32> = set.tabs.iter().map(|t| t.position).collect();
    assert_eq!(positions, [0, 1, 2]);
    assert_eq!(set.tabs[2].url.as_str(), "https://c.example/");
    assert_eq!(store.get(set.id).await.unwrap(), Some(set));
}

#[tokio::test]
async fn launch_target_and_optional_fields_round_trip() {
    let store = Store::open_in_memory().await.unwrap();
    let mut first = tab("https://ledger.example/");
    first.title = Some("Ledger".into());

    let set = store
        .create(NewTabSet {
            name: "Contabilidad".into(),
            color: Some("#e0a030".into()),
            tabs: vec![first],
            target: LaunchTarget {
                browser: Some(BrowserKind::Other("vivaldi".into())),
                profile: Some("Work".into()),
            },
        })
        .await
        .unwrap();

    let loaded = store.get(set.id).await.unwrap().unwrap();
    assert_eq!(loaded.color.as_deref(), Some("#e0a030"));
    assert_eq!(loaded.tabs[0].title.as_deref(), Some("Ledger"));
    assert_eq!(
        loaded.target.browser,
        Some(BrowserKind::Other("vivaldi".into()))
    );
    assert_eq!(loaded.target.profile.as_deref(), Some("Work"));
}

#[tokio::test]
async fn list_returns_live_sets_sorted_by_name() {
    let store = Store::open_in_memory().await.unwrap();
    for name in ["Ops", "admin", "Contabilidad"] {
        store.create(new_set(name, &[])).await.unwrap();
    }

    let names: Vec<String> = store
        .list()
        .await
        .unwrap()
        .into_iter()
        .map(|s| s.name)
        .collect();

    assert_eq!(names, ["admin", "Contabilidad", "Ops"]);
}

#[tokio::test]
async fn update_replaces_tabs_and_bumps_updated_at() {
    let store = Store::open_in_memory().await.unwrap();
    let created = store
        .create(new_set(
            "Ops",
            &["https://a.example/", "https://b.example/"],
        ))
        .await
        .unwrap();

    let mut edited = created.clone();
    edited.name = "Operations".into();
    edited.tabs = vec![tab("https://z.example/")];
    let saved = store.update(&edited).await.unwrap();

    assert!(saved.updated_at > created.updated_at);
    assert_eq!(saved.name, "Operations");
    assert_eq!(saved.tabs.len(), 1);
    assert_eq!(saved.tabs[0].position, 0);
    assert_eq!(store.get(created.id).await.unwrap(), Some(saved));
}

#[tokio::test]
async fn delete_leaves_a_tombstone() {
    let store = Store::open_in_memory().await.unwrap();
    let set = store
        .create(new_set("Ops", &["https://a.example/"]))
        .await
        .unwrap();

    store.delete(set.id).await.unwrap();

    assert!(store.list().await.unwrap().is_empty());
    let tomb = store.get(set.id).await.unwrap().unwrap();
    assert!(tomb.deleted);
    assert_eq!(
        tomb.tabs, set.tabs,
        "a tombstone keeps its tabs, so it can be restored"
    );
    assert!(tomb.updated_at > set.updated_at);
    assert_eq!(tomb.updated_by, store.device_id());
}

#[tokio::test]
async fn update_rejects_unknown_and_deleted_sets() {
    let store = Store::open_in_memory().await.unwrap();
    let set = store.create(new_set("Ops", &[])).await.unwrap();

    let mut unknown = set.clone();
    unknown.id = Uuid::now_v7();
    assert!(matches!(
        store.update(&unknown).await,
        Err(Error::NotFound(id)) if id == unknown.id
    ));

    store.delete(set.id).await.unwrap();
    assert!(matches!(
        store.update(&set).await,
        Err(Error::Deleted(id)) if id == set.id
    ));
    assert!(matches!(
        store.delete(unknown.id).await,
        Err(Error::NotFound(_))
    ));
}

#[tokio::test]
async fn blank_names_are_rejected() {
    let store = Store::open_in_memory().await.unwrap();
    assert!(matches!(
        store.create(new_set("   ", &[])).await,
        Err(Error::EmptyName)
    ));
}

#[tokio::test]
async fn data_and_device_id_persist_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("quiver.db");

    let (device, id) = {
        let store = Store::open(&path).await.unwrap();
        let set = store.create(new_set("Ops", &[])).await.unwrap();
        (store.device_id(), set.id)
    };

    let store = Store::open(&path).await.unwrap();
    assert_eq!(store.device_id(), device);
    assert_eq!(store.get(id).await.unwrap().unwrap().name, "Ops");
}

/// A task stopped in the middle of a query, as when sync restarts, must not
/// take the in-memory database with it.
#[tokio::test(flavor = "multi_thread")]
async fn an_in_memory_store_survives_a_cancelled_query() {
    let store = Store::open_in_memory().await.unwrap();
    store.create(new_set("Work", &[])).await.unwrap();

    for spins in 0..500 {
        let busy = store.clone();
        let task = tokio::spawn(async move { busy.peers().await });
        for _ in 0..spins % 50 {
            tokio::task::yield_now().await;
        }
        task.abort();
        let _ = task.await;
    }

    assert_eq!(store.list().await.unwrap()[0].name, "Work");
}
