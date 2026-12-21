//! What the GUI needs from the outside world: the store, the launcher and
//! sync. The window talks to a [`Backend`] so tests can swap in a fake.

use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::Duration;

use quiver_core::{
    BrowserKind, Keep, LaunchSettings, LaunchTarget, NewTabSet, SetConflicts, Store, SyncSettings,
    TabEntry, TabSet,
};
use quiver_launch::{Environment, Window};
use quiver_sync::{
    KeyringTokens, PairTicket, PeerStatus, QueueStatus, SyncActivity, SyncHost, TokenError,
};
use tokio::runtime::Handle;
use tokio::sync::watch;
use url::Url;
use uuid::Uuid;

pub type OpenFuture = Pin<Box<dyn Future<Output = Result<String, String>>>>;
/// Resolves to the browser windows that are open.
pub type CaptureFuture = Pin<Box<dyn Future<Output = Result<Vec<Window>, CaptureError>>>>;

/// Why the open windows could not be read.
#[derive(Clone, Debug, PartialEq)]
pub enum CaptureError {
    /// The default browser is not one capture can read; `None` when there
    /// is no default browser.
    Unsupported {
        browser: Option<String>,
    },
    Failed(String),
}

impl std::fmt::Display for CaptureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported {
                browser: Some(browser),
            } => write!(f, "capturing tabs from {browser} is not supported"),
            Self::Unsupported { browser: None } => f.write_str("no default browser found"),
            Self::Failed(reason) => f.write_str(reason),
        }
    }
}
/// Resolves to how long the relay took to accept us.
pub type RelayFuture = Pin<Box<dyn Future<Output = Result<Duration, String>>>>;
/// Resolves to a pairing ticket, or to the name of the device just paired.
pub type PairFuture = Pin<Box<dyn Future<Output = Result<String, String>>>>;
/// The last sync with each paired device, by endpoint id.
pub type DeviceStatuses = watch::Receiver<HashMap<String, PeerStatus>>;

/// How long "Test connection" waits before calling the relay unreachable.
const RELAY_TEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Whether a relay token is in the system keyring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyringToken {
    Missing,
    Saved,
    /// There is no keyring to keep a token in; the reason says why.
    Unavailable(String),
}

/// A paired device, as the Sync screen lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    /// The device's iroh endpoint id.
    pub id: String,
    pub name: Option<String>,
    pub status: PeerStatus,
}

/// What the Sync screen shows when it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncState {
    pub settings: SyncSettings,
    pub token: KeyringToken,
}

pub trait Backend {
    /// Every set, as stored now.
    fn list(&self) -> Result<Vec<TabSet>, String>;
    /// Changes whenever sync brings in sets from another device.
    fn sync_changes(&self) -> watch::Receiver<u64>;
    /// Creates a set called `name` holding `tabs`.
    fn create(&self, name: &str, tabs: Vec<TabEntry>) -> Result<TabSet, String>;
    /// Persists `set` and returns the stored version.
    fn save(&self, set: &TabSet) -> Result<TabSet, String>;
    /// Opens `set` as given (its target decides the browser). Resolves to a
    /// short description of the browser used.
    fn open(&self, set: TabSet) -> OpenFuture;
    /// Reads the windows the default browser has open. Never writes to the
    /// browser's files.
    fn capture(&self) -> CaptureFuture;
    /// Deletes the set. The store keeps a tombstone so sync can see it.
    fn delete(&self, id: Uuid) -> Result<(), String>;
    /// Sets changed on this device and another without either seeing the
    /// other, deleted ones included, with what each side has.
    fn conflicts(&self) -> Result<Vec<SetConflicts>, String>;
    /// Settles a set's conflicts on every device. With [`Keep::Both`] their
    /// version is also saved as a new set, returned here.
    fn resolve(&self, id: Uuid, keep: Keep) -> Result<Option<TabSet>, String>;
    /// This machine's sync settings and whether a relay token is saved.
    fn sync_state(&self) -> Result<SyncState, String>;
    /// Saves the settings. A `token` goes to the system keyring first; if it
    /// cannot be stored there, nothing is saved.
    fn save_sync(&self, settings: &SyncSettings, token: Option<&str>) -> Result<(), String>;
    /// Removes the relay token from the keyring.
    fn forget_token(&self) -> Result<(), String>;
    /// Connects to `relay` once, with `token` or, if `None`, the saved one.
    fn test_relay(&self, relay: Url, token: Option<String>) -> RelayFuture;
    /// The paired devices, with how the last sync with each went.
    fn devices(&self) -> Result<Vec<Device>, String>;
    /// Changes whenever a device pairs or a sync with one ends.
    fn device_statuses(&self) -> DeviceStatuses;
    /// Whether sync is off, waiting, running or failed to start.
    fn sync_activity(&self) -> watch::Receiver<SyncActivity>;
    /// How the last round with the change queue went; `None` with no queue set.
    fn queue_status(&self) -> watch::Receiver<Option<QueueStatus>>;
    /// Makes a one-time ticket for another device to pair with this one.
    fn invite(&self) -> PairFuture;
    /// Pairs with the device that made `ticket`. Resolves to its name.
    fn join(&self, ticket: &str) -> PairFuture;
    /// Names a paired device; `None` clears the name.
    fn rename_device(&self, id: &str, name: Option<&str>) -> Result<(), String>;
    /// Removes a device from the sync group, on every member. It has to pair
    /// again to come back.
    fn remove_device(&self, id: &str) -> Result<(), String>;
    /// Puts `text` on the system clipboard.
    fn copy(&self, text: String) -> Result<(), String>;
    /// The folder that holds the database, for backups.
    fn data_dir(&self) -> PathBuf;
    /// Opens a web address or a folder in the user's default app.
    fn open_external(&self, target: &str) -> Result<(), String>;
    /// The supported browsers installed on this machine, Zen first.
    fn browsers(&self) -> Vec<BrowserKind>;
    /// This machine's launch settings.
    fn launch_settings(&self) -> Result<LaunchSettings, String>;
    /// Saves the launch settings.
    fn save_launch_settings(&self, settings: &LaunchSettings) -> Result<(), String>;
}

/// The browser a set opened in, and the one it was meant for when Quiver
/// does not support that one.
fn describe(launched: &quiver_launch::Launched) -> String {
    let browser = launched.browser.kind.to_string();
    match &launched.instead_of {
        Some(BrowserKind::Other(name)) => format!("{browser} ({name} is not supported)"),
        Some(other) => format!("{browser} ({other} is not supported)"),
        None => browser,
    }
}

/// Why a device the user picked cannot be changed.
const NOT_PAIRED: &str = "that device is no longer paired";

/// The real backend: SQLite store, the Linux launcher and the sync host.
pub struct StoreBackend {
    runtime: Handle,
    store: Store,
    env: Environment,
    sync: SyncHost,
}

impl StoreBackend {
    pub fn new(runtime: Handle, store: Store, env: Environment, sync: SyncHost) -> Self {
        Self {
            runtime,
            store,
            env,
            sync,
        }
    }

    /// Starts sync if the settings say so, or stops it, in the background.
    pub fn apply_sync(&self) {
        let sync = self.sync.clone();
        self.runtime.spawn(async move {
            if let Err(e) = sync.apply().await {
                eprintln!("quiver: sync did not start: {e}");
            }
        });
    }

    /// Passes a local change on to the paired devices soon.
    fn changed<T>(&self, result: Result<T, String>) -> Result<T, String> {
        if result.is_ok() {
            self.sync.nudge();
        }
        result
    }
}

impl Backend for StoreBackend {
    fn list(&self) -> Result<Vec<TabSet>, String> {
        self.runtime
            .block_on(self.store.list())
            .map_err(|e| e.to_string())
    }

    fn sync_changes(&self) -> watch::Receiver<u64> {
        self.sync.changes()
    }

    fn create(&self, name: &str, tabs: Vec<TabEntry>) -> Result<TabSet, String> {
        let new = NewTabSet {
            name: name.to_owned(),
            tabs,
            ..NewTabSet::default()
        };
        let created = self
            .runtime
            .block_on(self.store.create(new))
            .map_err(|e| e.to_string());
        self.changed(created)
    }

    fn save(&self, set: &TabSet) -> Result<TabSet, String> {
        let saved = self
            .runtime
            .block_on(self.store.update(set))
            .map_err(|e| e.to_string());
        self.changed(saved)
    }

    fn open(&self, set: TabSet) -> OpenFuture {
        let env = self.env.clone();
        // The launcher blocks while it waits for a browser window; keep that
        // off the UI thread.
        let settings = match self.launch_settings() {
            Ok(settings) => settings,
            Err(e) => return Box::pin(async move { Err(e) }),
        };
        let task = self
            .runtime
            .spawn_blocking(move || quiver_launch::launch(&env, &set, &settings));
        Box::pin(async move {
            match task.await {
                Ok(Ok(launched)) => Ok(describe(&launched)),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(format!("launcher crashed: {e}")),
            }
        })
    }

    fn capture(&self) -> CaptureFuture {
        let env = self.env.clone();
        // Reading a large session file takes a moment; keep it off the UI thread.
        let task = self.runtime.spawn_blocking(move || {
            quiver_launch::capture(&env, &LaunchTarget::default()).map_err(|e| match e {
                // `resolve` names a missing default browser "unknown".
                quiver_launch::Error::CaptureUnsupported(BrowserKind::Other(name)) => {
                    CaptureError::Unsupported {
                        browser: (name != "unknown").then_some(name),
                    }
                }
                e => CaptureError::Failed(e.to_string()),
            })
        });
        Box::pin(async move {
            task.await
                .map_err(|e| CaptureError::Failed(format!("capture crashed: {e}")))?
        })
    }

    fn delete(&self, id: Uuid) -> Result<(), String> {
        let deleted = self
            .runtime
            .block_on(self.store.delete(id))
            .map_err(|e| e.to_string());
        self.changed(deleted)
    }

    fn conflicts(&self) -> Result<Vec<SetConflicts>, String> {
        self.runtime
            .block_on(self.store.conflicts())
            .map_err(|e| e.to_string())
    }

    fn resolve(&self, id: Uuid, keep: Keep) -> Result<Option<TabSet>, String> {
        let resolved = self
            .runtime
            .block_on(self.store.resolve(id, keep))
            .map_err(|e| e.to_string());
        self.changed(resolved)
    }

    fn sync_state(&self) -> Result<SyncState, String> {
        let settings = self
            .runtime
            .block_on(self.store.sync_settings())
            .map_err(|e| e.to_string())?;
        let token = match self.keyring(|tokens| tokens.get()) {
            Ok(Some(_)) => KeyringToken::Saved,
            Ok(None) => KeyringToken::Missing,
            Err(e) => KeyringToken::Unavailable(e),
        };
        Ok(SyncState { settings, token })
    }

    fn save_sync(&self, settings: &SyncSettings, token: Option<&str>) -> Result<(), String> {
        if let Some(token) = token {
            let token = token.to_owned();
            self.keyring(move |tokens| tokens.set(&token))?;
        }
        self.runtime
            .block_on(self.store.set_sync_settings(settings))
            .map_err(|e| e.to_string())?;
        self.apply_sync();
        Ok(())
    }

    fn forget_token(&self) -> Result<(), String> {
        self.keyring(|tokens| tokens.clear())?;
        self.apply_sync();
        Ok(())
    }

    fn test_relay(&self, relay: Url, token: Option<String>) -> RelayFuture {
        let task = self.runtime.spawn(async move {
            let token = match token {
                Some(token) => Some(token),
                // No saved token, or no keyring, both mean: try without one.
                None => tokio::task::spawn_blocking(|| KeyringTokens::open()?.get())
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .flatten(),
            };
            quiver_sync::test_relay(&relay, token, RELAY_TEST_TIMEOUT)
                .await
                .map_err(|e| e.to_string())
        });
        Box::pin(async move {
            task.await
                .unwrap_or_else(|e| Err(format!("relay test crashed: {e}")))
        })
    }

    fn devices(&self) -> Result<Vec<Device>, String> {
        let peers = self
            .runtime
            .block_on(self.store.peers())
            .map_err(|e| e.to_string())?;
        let statuses = self.sync.statuses().borrow().clone();
        Ok(peers
            .into_iter()
            .map(|peer| Device {
                status: statuses.get(&peer.endpoint_id).cloned().unwrap_or_default(),
                id: peer.endpoint_id,
                name: peer.name,
            })
            .collect())
    }

    fn device_statuses(&self) -> DeviceStatuses {
        self.sync.statuses()
    }

    fn sync_activity(&self) -> watch::Receiver<SyncActivity> {
        self.sync.activity()
    }

    fn queue_status(&self) -> watch::Receiver<Option<QueueStatus>> {
        self.sync.queue_status()
    }

    fn invite(&self) -> PairFuture {
        let sync = self.sync.clone();
        self.spawn(async move { sync.invite().await.map(|ticket| ticket.to_string()) })
    }

    fn join(&self, ticket: &str) -> PairFuture {
        let ticket = match ticket.trim().parse::<PairTicket>() {
            Ok(ticket) => ticket,
            Err(e) => return Box::pin(std::future::ready(Err(e.to_string()))),
        };
        let sync = self.sync.clone();
        self.spawn(async move {
            let peer = sync.join(&ticket).await?;
            Ok(peer.name.unwrap_or_else(|| "the device".into()))
        })
    }

    fn rename_device(&self, id: &str, name: Option<&str>) -> Result<(), String> {
        let renamed = self
            .runtime
            .block_on(self.store.rename_peer(id, name))
            .map_err(|e| e.to_string())?;
        renamed.then_some(()).ok_or_else(|| NOT_PAIRED.into())
    }

    /// Removes the device from the sync group. The nudge passes the removal
    /// and the new group key on to the other members.
    fn remove_device(&self, id: &str) -> Result<(), String> {
        let removed = self
            .runtime
            .block_on(self.store.remove_peer(id))
            .map_err(|e| e.to_string())?;
        self.changed(removed.then_some(()).ok_or_else(|| NOT_PAIRED.into()))
    }

    fn copy(&self, text: String) -> Result<(), String> {
        freya::prelude::Clipboard::set(text)
            .map_err(|_| "the clipboard is not available".to_owned())
    }

    fn data_dir(&self) -> PathBuf {
        data_dir(&self.env)
    }

    fn browsers(&self) -> Vec<BrowserKind> {
        quiver_launch::installed_browsers(&self.env)
            .into_iter()
            .map(|browser| browser.kind)
            .collect()
    }

    fn launch_settings(&self) -> Result<LaunchSettings, String> {
        self.runtime
            .block_on(self.store.launch_settings())
            .map_err(|e| e.to_string())
    }

    fn save_launch_settings(&self, settings: &LaunchSettings) -> Result<(), String> {
        self.runtime
            .block_on(self.store.set_launch_settings(settings))
            .map_err(|e| e.to_string())
    }

    fn open_external(&self, target: &str) -> Result<(), String> {
        let mut child = std::process::Command::new("xdg-open")
            .arg(target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("could not run xdg-open: {e}"))?;
        // Reap it, so it does not linger as a zombie.
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

/// `$XDG_DATA_HOME/quiver`: the database lives here, shared with the CLI.
pub fn data_dir(env: &Environment) -> PathBuf {
    env.data_home.join("quiver")
}

impl StoreBackend {
    /// Runs `work` on the runtime, so it keeps going while the UI waits.
    fn spawn(
        &self,
        work: impl Future<Output = Result<String, String>> + Send + 'static,
    ) -> PairFuture {
        let task = self.runtime.spawn(work);
        Box::pin(async move {
            task.await
                .unwrap_or_else(|e| Err(format!("pairing crashed: {e}")))
        })
    }

    /// Runs `call` on the system keyring. Keyring calls block on D-Bus, so they
    /// run on a blocking thread.
    fn keyring<T: Send + 'static>(
        &self,
        call: impl FnOnce(&KeyringTokens) -> Result<T, TokenError> + Send + 'static,
    ) -> Result<T, String> {
        let task = self
            .runtime
            .spawn_blocking(move || call(&KeyringTokens::open()?));
        self.runtime
            .block_on(task)
            .map_err(|e| format!("keyring crashed: {e}"))?
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use quiver_launch::WindowWait;
    use quiver_sync::LoadCredentials;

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
        // Tests never reach the system keyring.
        let credentials: LoadCredentials = Arc::new(|| Err("no keyring in tests".into()));
        let sync = SyncHost::new(store.clone(), credentials, false, Duration::from_secs(3600));
        StoreBackend::new(runtime.handle().clone(), store, env, sync)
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

        // The test environment has no default browser.
        assert_eq!(
            runtime.block_on(backend.capture()).unwrap_err(),
            CaptureError::Unsupported { browser: None }
        );
    }

    #[test]
    fn launch_settings_are_saved() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let backend = backend(&runtime);
        assert_eq!(
            backend.launch_settings().unwrap(),
            LaunchSettings::default()
        );
        let on = LaunchSettings {
            xdg_open_fallback: true,
        };

        backend.save_launch_settings(&on).unwrap();

        assert_eq!(backend.launch_settings().unwrap(), on);
    }

    #[test]
    fn no_browser_is_installed_in_an_empty_environment() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();

        assert!(backend(&runtime).browsers().is_empty());
    }

    #[test]
    fn describe_names_the_browser_and_any_unsupported_one_it_replaced() {
        let zen = |instead_of| quiver_launch::Launched {
            browser: quiver_launch::DetectedBrowser {
                kind: BrowserKind::Zen,
                command: vec!["zen".into()],
                desktop_id: None,
            },
            instead_of,
        };

        assert_eq!(describe(&zen(None)), "zen");
        assert_eq!(
            describe(&zen(Some(BrowserKind::Other("vivaldi-stable".into())))),
            "zen (vivaldi-stable is not supported)"
        );
    }

    #[test]
    fn sync_settings_are_saved_without_touching_the_keyring() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let backend = backend(&runtime);
        let settings = SyncSettings {
            enabled: true,
            relay: Some("https://relay.example/".parse().unwrap()),
            queue: Some("https://queue.example/".parse().unwrap()),
        };

        backend.save_sync(&settings, None).unwrap();

        assert_eq!(backend.sync_state().unwrap().settings, settings);
    }

    #[test]
    fn a_relay_test_reports_an_unreachable_relay() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let backend = backend(&runtime);
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let relay: Url = format!("http://{}/", free.local_addr().unwrap())
            .parse()
            .unwrap();
        drop(free);

        let result = runtime.block_on(backend.test_relay(relay, Some("token".into())));

        let error = result.unwrap_err();
        assert!(error.starts_with("could not reach the relay"), "{error}");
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

    #[test]
    fn data_is_kept_in_the_quiver_folder_under_the_data_home() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let backend = backend(&runtime);

        assert_eq!(backend.data_dir(), PathBuf::from("/nonexistent/quiver"));
    }
}
