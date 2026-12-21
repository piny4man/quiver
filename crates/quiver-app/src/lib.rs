//! The Quiver desktop app. The `quiver-app` binary in the `quiver` package
//! calls [`run`].

mod about;
mod app;
mod backend;
mod browsers;
mod conflicts;
pub mod desktop;
mod devices;
mod editor;
mod icons;
mod layout;
mod palette;
mod settings;
mod shortcuts;
mod sync;
mod sync_indicator;
mod theme;

use std::path::PathBuf;
use std::rc::Rc;

use freya::prelude::*;
use quiver_core::Store;
use quiver_launch::Environment;
use quiver_sync::SyncHost;

use crate::app::QuiverApp;
use crate::backend::StoreBackend;

/// Opens the store and runs the app window until it closes.
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Multi-threaded so the backend's `Handle::block_on` calls can make
    // progress from the UI thread.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let _runtime_guard = runtime.enter();

    let env = Environment::from_env();
    add_to_launcher(&env);
    let path = database_path(&env);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let store = runtime.block_on(Store::open(&path))?;
    let sets = runtime.block_on(store.list())?;
    let sync = SyncHost::system(store.clone());
    let backend = StoreBackend::new(runtime.handle().clone(), store, env, sync);
    backend.apply_sync();

    launch(
        LaunchConfig::new().with_window(
            WindowConfig::new_app(QuiverApp::new(Rc::new(backend), sets))
                .with_title("Quiver")
                .with_app_id(desktop::APP_ID)
                .with_icon(LaunchConfig::window_icon(desktop::WINDOW_ICON))
                .with_size(960., 640.),
        ),
    );
    Ok(())
}

/// Writes the launcher entry for this binary, or refreshes it when the app
/// moved or the icons changed. Skipped under `cargo run`, so a dev build
/// never takes over the installed entry.
fn add_to_launcher(env: &Environment) {
    if std::env::var_os("CARGO_MANIFEST_DIR").is_some() {
        return;
    }
    let result = std::env::current_exe().and_then(|exe| desktop::install(&env.data_home, &exe));
    if let Err(e) = result {
        eprintln!("quiver-app: could not add Quiver to the app launcher: {e}");
    }
}

/// `$XDG_DATA_HOME/quiver/quiver.db`, shared with the CLI.
fn database_path(env: &Environment) -> PathBuf {
    backend::data_dir(env).join("quiver.db")
}
