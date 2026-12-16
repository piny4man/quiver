//! What the GUI needs from the outside world: the store and the launcher.
//! The window talks to a [`Backend`] so tests can swap in a fake.

use std::future::Future;
use std::pin::Pin;

use quiver_core::{LaunchTarget, NewTabSet, Store, TabEntry, TabSet};
use quiver_launch::{Environment, Window};
use tokio::runtime::Handle;
use uuid::Uuid;

pub type OpenFuture = Pin<Box<dyn Future<Output = Result<String, String>>>>;

pub trait Backend {
    /// Creates a set called `name` holding `tabs`.
    fn create(&self, name: &str, tabs: Vec<TabEntry>) -> Result<TabSet, String>;
    /// Persists `set` and returns the stored version.
    fn save(&self, set: &TabSet) -> Result<TabSet, String>;
    /// Opens `set` as given (its target decides the browser). Resolves to a
    /// short description of the browser used.
    fn open(&self, set: TabSet) -> OpenFuture;
    /// Reads the windows the default browser has open. Never writes to the
    /// browser's files.
    fn capture(&self) -> Result<Vec<Window>, String>;
    /// Deletes the set. The store keeps a tombstone so sync can see it.
    fn delete(&self, id: Uuid) -> Result<(), String>;
}

/// The real backend: SQLite store plus the Linux launcher.
pub struct StoreBackend {
    runtime: Handle,
    store: Store,
    env: Environment,
}

impl StoreBackend {
    pub fn new(runtime: Handle, store: Store, env: Environment) -> Self {
        Self {
            runtime,
            store,
            env,
        }
    }
}

impl Backend for StoreBackend {
    fn create(&self, name: &str, tabs: Vec<TabEntry>) -> Result<TabSet, String> {
        let new = NewTabSet {
            name: name.to_owned(),
            tabs,
            ..NewTabSet::default()
        };
        self.runtime
            .block_on(self.store.create(new))
            .map_err(|e| e.to_string())
    }

    fn save(&self, set: &TabSet) -> Result<TabSet, String> {
        self.runtime
            .block_on(self.store.update(set))
            .map_err(|e| e.to_string())
    }

    fn open(&self, set: TabSet) -> OpenFuture {
        let env = self.env.clone();
        // The launcher blocks while it waits for a browser window; keep that
        // off the UI thread.
        let task = self
            .runtime
            .spawn_blocking(move || quiver_launch::launch(&env, &set));
        Box::pin(async move {
            match task.await {
                Ok(Ok(browser)) => Ok(browser.kind.to_string()),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(format!("launcher crashed: {e}")),
            }
        })
    }

    fn capture(&self) -> Result<Vec<Window>, String> {
        quiver_launch::capture(&self.env, &LaunchTarget::default()).map_err(|e| e.to_string())
    }

    fn delete(&self, id: Uuid) -> Result<(), String> {
        self.runtime
            .block_on(self.store.delete(id))
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::Duration;

    use quiver_launch::WindowWait;

    use super::*;

    fn backend(runtime: &tokio::runtime::Runtime) -> StoreBackend {
        let store = runtime.block_on(Store::open_in_memory()).unwrap();
        let nowhere = PathBuf::from("/nonexistent");
        let env = Environment {
            home: nowhere.clone(),
            config_home: nowhere.clone(),
            config_dirs: vec![],
            data_home: nowhere,
            data_dirs: vec![],
            path: vec![],
            desktops: vec![],
            window_wait: WindowWait::Fixed(Duration::ZERO),
        };
        StoreBackend::new(runtime.handle().clone(), store, env)
    }

    #[test]
    fn create_then_save_persists_changes() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let backend = backend(&runtime);

        let mut set = backend.create("Inbox", vec![]).unwrap();
        set.name = "Reading".into();
        let saved = backend.save(&set).unwrap();

        assert_eq!(saved.name, "Reading");
        let stored = runtime.block_on(backend.store.get(set.id)).unwrap();
        assert_eq!(stored.map(|s| s.name).as_deref(), Some("Reading"));
    }

    #[test]
    fn open_reports_launch_errors() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let backend = backend(&runtime);
        let set = backend.create("Empty", vec![]).unwrap();

        let result = runtime.block_on(backend.open(set));

        assert_eq!(result.unwrap_err(), "the tab set has no tabs");
    }

    #[test]
    fn create_keeps_the_given_tabs_in_order() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let backend = backend(&runtime);
        let tabs = ["https://a.example/", "https://b.example/"]
            .map(|u| TabEntry::new(u.parse().unwrap()))
            .to_vec();

        let set = backend.create("Captured", tabs).unwrap();

        let urls: Vec<_> = set.tabs.iter().map(|t| t.url.as_str()).collect();
        assert_eq!(urls, ["https://a.example/", "https://b.example/"]);
    }

    #[test]
    fn capture_reports_errors_instead_of_panicking() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let backend = backend(&runtime);

        assert!(backend.capture().is_err());
    }

    #[test]
    fn delete_removes_the_set_from_the_list() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let backend = backend(&runtime);
        let gone = backend.create("Old", vec![]).unwrap();
        let kept = backend.create("Kept", vec![]).unwrap();

        backend.delete(gone.id).unwrap();

        let names: Vec<_> = runtime
            .block_on(backend.store.list())
            .unwrap()
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, [kept.name]);
        assert!(
            backend.delete(gone.id).is_err(),
            "a deleted set cannot be deleted again"
        );
    }
}
