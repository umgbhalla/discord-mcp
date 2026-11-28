//! Discord operations shared by the executable and its MCP server.
//!
//! The `native` feature (default) adds the Discord client itself: sockets,
//! keychain, login and the SQLite inbox store. Without it the crate holds the
//! portable inbox contract, gateway reducer and response models.

mod api;
#[cfg(feature = "native")]
mod credentials;
pub mod engine;
#[cfg(feature = "native")]
mod gateway;
#[path = "gateway/driver.rs"]
pub mod gateway_driver;
#[path = "gateway/protocol.rs"]
pub mod gateway_protocol;
#[path = "gateway/zlib.rs"]
pub mod gateway_zlib;
pub mod inbox;
mod json;
#[cfg(feature = "native")]
#[path = "session/local_inbox.rs"]
pub mod local_inbox;
mod model;
pub mod platform;
#[cfg(feature = "native")]
mod session;
mod snowflake;
#[cfg(feature = "native")]
mod transport;

#[cfg(feature = "native")]
use std::sync::Arc;

#[cfg(feature = "native")]
use anyhow::Result;

pub use api::{Query, rest};
#[cfg(feature = "native")]
pub use credentials::{clear_profile_login, clear_saved_login};
#[cfg(feature = "native")]
pub use gateway::MemberFilter;
pub use inbox::{FoundUser, Unread};
pub use json::ValueExt;
#[cfg(feature = "native")]
pub use local_inbox::data_dir;
pub use model::{Channel, Dm, Guild, Message, SearchResult, Thread, User, sidebar_order};
#[cfg(feature = "native")]
pub use session::{LoginSession, LoginStatus};
pub use snowflake::{
    from_unix_ms as snowflake_at, parse as parse_snowflake, rfc3339, search_bound,
};
#[cfg(feature = "native")]
pub use transport::is_auth_error;

#[cfg(feature = "native")]
use credentials::Credentials;
#[cfg(feature = "native")]
use gateway::Gateway;
#[cfg(feature = "native")]
use inbox::Inbox;
#[cfg(feature = "native")]
use transport::{AuthError, Transport};

#[cfg(feature = "native")]
pub struct Discord {
    transport: Arc<Transport>,
    credentials: Arc<Credentials>,
    gateway: Arc<Gateway>,
    inbox: Arc<Inbox>,
    /// Platform ports owned by the native client (see `platform::native`).
    connector: platform::native::NativeGateway,
    wake: platform::native::WakeSlot,
}

#[cfg(feature = "native")]
impl Discord {
    /// Ends the Gateway session resumably, for a serving process that drains
    /// on a signal. Dropping the client does the same.
    pub fn shutdown(&self) {
        self.gateway.shutdown();
    }
}

#[cfg(feature = "native")]
impl Drop for Discord {
    fn drop(&mut self) {
        self.gateway.shutdown();
    }
}

#[cfg(feature = "native")]
impl Discord {
    pub fn from_saved_login() -> Result<Self> {
        Self::from_profile(None)
    }

    /// Each native client keeps the selected keychain profile for its lifetime.
    /// A provisioned environment token takes precedence over profile selection.
    pub fn from_profile(profile: Option<&str>) -> Result<Self> {
        let inbox = Arc::new(Inbox::new());
        let gateway = Arc::new(Gateway::new(inbox.clone()));
        let observer = gateway.clone();
        let transport = Arc::new(Transport::new()?);
        Ok(Self {
            credentials: Arc::new(Credentials::load(profile, move || {
                observer.credentials_changed();
            })?),
            connector: platform::native::NativeGateway::new(Arc::clone(&transport)),
            wake: platform::native::WakeSlot::default(),
            transport,
            gateway,
            inbox,
        })
    }

    pub fn start_gateway(&self) {
        self.gateway
            .start(self.transport.clone(), self.credentials.clone());
    }

    pub fn has_token(&self) -> bool {
        self.credentials.has_token()
    }

    pub fn disconnect(&self) {
        self.gateway.set_online(false);
    }

    pub async fn unread(&self, include_muted: bool) -> Result<Vec<Unread>> {
        self.credentials
            .read_for_login(async {
                self.connect_gateway()?;
                self.gateway.unread(include_muted).await
            })
            .await
    }

    pub async fn find_users(&self, query: &str, guild_id: Option<&str>) -> Result<Vec<FoundUser>> {
        self.credentials
            .read_for_login(async {
                self.connect_gateway()?;
                self.gateway.find_users(query, guild_id).await
            })
            .await
    }

    pub async fn resolve_mentions(&self, texts: Vec<&mut String>) {
        self.gateway.resolve_mentions(texts).await;
    }

    fn connect_gateway(&self) -> Result<()> {
        if !self.credentials.has_token() {
            return Err(AuthError::NotLoggedIn.into());
        }
        self.gateway.set_online(true);
        Ok(())
    }
}
