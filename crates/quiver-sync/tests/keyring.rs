//! Talks to this machine's real keyring, so it is ignored by default:
//! `cargo test -p quiver-sync --test keyring -- --ignored`.

use quiver_sync::KeyringTokens;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the real system keyring"]
async fn the_system_keyring_round_trips_a_token_from_a_blocking_thread() {
    let outcome = tokio::task::spawn_blocking(|| {
        let tokens = KeyringTokens::open().expect("a running keyring");
        let before = tokens.get().unwrap();

        tokens.set("quiver-test-token").unwrap();
        let read = tokens.get().unwrap();

        match before {
            Some(token) => tokens.set(&token).unwrap(),
            None => tokens.clear().unwrap(),
        }
        read
    })
    .await
    .unwrap();

    assert_eq!(outcome.as_deref(), Some("quiver-test-token"));
}
