//! Discord REST operations.

mod channels;
mod guilds;
mod messages;
mod search;
mod users;

use crate::{Discord, inbox::read::Raw, transport::AuthError};
use anyhow::Result;
use serde_json::Value;
use wreq::Method;

/// Query string parameters; `None` values are left out.
#[derive(Default)]
pub struct Query(Vec<(&'static str, String)>);

impl Query {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "lets callers pass literals and owned strings alike"
    )]
    pub fn set(mut self, key: &'static str, value: impl ToString) -> Self {
        self.0.push((key, value.to_string()));
        self
    }

    #[must_use]
    pub fn set_opt(self, key: &'static str, value: Option<impl ToString>) -> Self {
        match value {
            Some(value) => self.set(key, value),
            None => self,
        }
    }
}

impl Discord {
    /// An authenticated API call. Marks the session as in use, which keeps
    /// the gateway connected.
    async fn call(
        &self,
        method: Method,
        path: &str,
        query: &Query,
        body: Option<&Value>,
    ) -> Result<Value> {
        let token = self.credentials.current().ok_or(AuthError::NotLoggedIn)?;
        self.gateway.set_online(true);
        let result = self
            .transport
            .call(method, path, &query.0, body, &token)
            .await;
        if matches!(
            result.as_ref().map_err(|e| e.downcast_ref()),
            Err(Some(AuthError::Rejected))
        ) {
            self.credentials.reject(&token);
        }
        result
    }

    /// One unretried call. A 401 forgets the token as [`Self::call`] does.
    pub(crate) async fn call_once(
        &self,
        method: Method,
        path: &str,
        query: &Query,
        body: Option<&Value>,
    ) -> Result<Raw> {
        let token = self.credentials.current().ok_or(AuthError::NotLoggedIn)?;
        self.gateway.set_online(true);
        let raw = self
            .transport
            .call_once(method, path, &query.0, body, &token)
            .await?;
        if raw.status == 401 {
            self.credentials.reject(&token);
            return Err(AuthError::Rejected.into());
        }
        Ok(raw)
    }

    pub(crate) async fn get(&self, path: &str, query: &Query) -> Result<Value> {
        self.call(Method::GET, path, query, None).await
    }
}
