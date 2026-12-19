//! A local relay for the sync tests.

use std::net::{Ipv4Addr, TcpListener};
use std::sync::Arc;

use iroh_relay::server::{
    Access, AccessControl, ClientRequest, RelayConfig, RelayUrls, Server, ServerConfig,
};
use url::Url;

pub const TOKEN: &str = "s3cret";

#[derive(Debug)]
struct SharedToken;

impl AccessControl for SharedToken {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        match request.auth_token() {
            Some(token) if token == TOKEN => Access::Allow,
            _ => Access::Deny {
                reason: Some("bad token".into()),
            },
        }
    }
}

/// A plain-HTTP relay on localhost that wants `TOKEN`.
pub async fn relay_server() -> (Server, Url) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let mut relay = RelayConfig::from_http_listener(listener).unwrap();
    relay.access = Arc::new(SharedToken);
    relay.relay_urls = Some(RelayUrls::new([url.clone().into()]).unwrap());
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    (Server::spawn(config).await.unwrap(), url)
}
