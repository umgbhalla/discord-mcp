//! The host-agnostic engine facade. A host supplies its [`Platform`] and its
//! inbox tracker view by implementing [`Runtime`]; the inbox read host
//! ([`Host`]) and the Discord logic above it are then implemented once, here,
//! for every host. Native stdio and the hosted account object differ only in
//! their platform adapters and lifecycle policy (`inbox::wake::Policy`).

use std::future::Future;

use anyhow::Result;

use crate::{
    inbox::{
        read::{Host, Raw},
        sql::Backend,
        tracker::View,
    },
    platform::{Clock, Http, Platform, Request},
};

/// Pause between background requests (preload, repair).
const BACKGROUND_PAUSE_MS: u64 = 300;

/// What a host supplies to run the shared engine.
pub trait Runtime {
    type Platform: Platform;
    type Backend: Backend;

    fn platform(&self) -> &Self::Platform;
    /// The host's trusted inbox view.
    fn view(&self) -> View<Self::Backend>;
    fn set_preloaded(&self, session: i64);
    /// A channel's guild from the host's live cache, if it knows it, so
    /// `guild_of` can skip a REST call. `Some(None)` means a known DM.
    fn cached_guild(&self, _channel_id: u64) -> Option<Option<u64>> {
        None
    }
}

impl<R: Runtime> Host for R {
    type Backend = R::Backend;

    fn view(&self) -> View<R::Backend> {
        Runtime::view(self)
    }

    fn now_ms(&self) -> i64 {
        self.platform().clock().now_ms()
    }

    fn random_id(&self) -> String {
        let mut bytes = [0u8; 16];
        self.platform().clock().fill_random(&mut bytes);
        bytes.iter().fold(String::with_capacity(32), |mut hex, b| {
            use std::fmt::Write;
            let _ = write!(hex, "{b:02x}");
            hex
        })
    }

    fn fetch(
        &self,
        path: &str,
        query: Vec<(&'static str, String)>,
    ) -> impl Future<Output = Result<Raw>> {
        self.platform().http().send(Request::get(path, query))
    }

    async fn guild_of(&self, channel_id: u64) -> Result<Option<u64>> {
        if let Some(known) = self.cached_guild(channel_id) {
            return Ok(known);
        }
        let raw = self
            .platform()
            .http()
            .send(Request::get(format!("/channels/{channel_id}"), Vec::new()))
            .await?;
        anyhow::ensure!(
            (200..300).contains(&raw.status),
            "Discord API {} reading channel {channel_id}",
            raw.status
        );
        Ok(raw.body["guild_id"].as_str().and_then(|id| id.parse().ok()))
    }

    fn pause(&self) -> impl Future<Output = ()> {
        self.platform().clock().sleep(BACKGROUND_PAUSE_MS)
    }

    fn set_preloaded(&self, session: i64) {
        Runtime::set_preloaded(self, session);
    }
}
