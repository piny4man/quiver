//! Quiver core: tab set model and local SQLite store.

pub mod model;
pub mod store;

pub use model::{
    BrowserKind, DeviceId, LaunchSettings, LaunchTarget, NewTabSet, Peer, Stamp, SyncSettings,
    TabEntry, TabSet,
};
pub use store::{Error, Store};
