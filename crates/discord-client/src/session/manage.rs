//! Native authentication session listing and revocation.

use anyhow::{Context, Result, bail};

use super::password;

impl crate::Discord {
    /// Revokes the active session. An environment override never changes the keyring.
    pub async fn revoke_login(&self) -> Result<()> {
        self.logout_sessions(None, |_, _| bail!("complete MFA in Discord"))
            .await
    }

    pub async fn auth_sessions(&self) -> Result<String> {
        let result = self.get("/auth/sessions", &crate::Query::new()).await?;
        let sessions = result["user_sessions"]
            .as_array()
            .context("Discord returned no session list")?;
        Ok(serde_json::to_string_pretty(sessions)?)
    }

    pub async fn revoke_sessions(&self, hashes: &[&str]) -> Result<()> {
        self.revoke_sessions_with_mfa(hashes, |_, _| {
            bail!("session logout needs MFA; use discord-mcp sessions logout")
        })
        .await
    }

    /// Re-submit only a session logout explicitly rejected with an MFA challenge.
    pub async fn revoke_sessions_with_mfa(
        &self,
        hashes: &[&str],
        ask: impl FnMut(&str, bool) -> Result<String>,
    ) -> Result<()> {
        if !(1..=64).contains(&hashes.len()) || hashes.iter().any(|s| s.trim().is_empty()) {
            bail!("supply between 1 and 64 non-empty session hashes from discord-mcp sessions");
        }
        self.logout_sessions(Some(hashes), ask).await
    }

    async fn logout_sessions(
        &self,
        hashes: Option<&[&str]>,
        ask: impl FnMut(&str, bool) -> Result<String>,
    ) -> Result<()> {
        use crate::transport::LoginHttp;
        let (generation, token) = self.credentials.snapshot();
        let token = token.ok_or(crate::AuthError::NotLoggedIn)?;
        let (path, body) = match hashes {
            Some(ids) => (
                "/auth/sessions/logout",
                serde_json::json!({"session_id_hashes":ids}),
            ),
            None => ("/auth/logout", serde_json::json!({})),
        };
        let http = LoginHttp::new()?;
        let mut response = http.post_once(path, &body, Some(&token), None).await?;
        if hashes.is_some() && response.status == 401 && response.body["code"] == 60003 {
            let challenge = &response.body["mfa"];
            let ticket = challenge["ticket"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("missing account verification ticket")?;
            let methods: Vec<_> = challenge["methods"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m["type"].as_str())
                .filter(|m| matches!(*m, "totp" | "sms" | "backup" | "password"))
                .collect();
            let (method, code) = password::mfa_input(&http, &methods, ticket, ask).await?;
            let verify_current = || {
                if self.credentials.with_generation(generation, || {
                    self.credentials.current().as_deref() == Some(&token)
                }) != Some(true)
                {
                    bail!("login changed during account verification");
                }
                Ok(())
            };
            verify_current()?;
            let verification = http
                .post_once(
                    "/mfa/finish",
                    &serde_json::json!({"ticket":ticket, "mfa_type":method, "data":code}),
                    Some(&token),
                    None,
                )
                .await?;
            if !(200..300).contains(&verification.status) {
                bail!(
                    "{}",
                    verification.message.unwrap_or_else(|| format!(
                        "account verification failed (HTTP {})",
                        verification.status
                    ))
                );
            }
            let proof = verification.body["token"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("Discord did not confirm account verification")?;
            verify_current()?;
            response = http
                .post_once(path, &body, Some(&token), Some(proof))
                .await?;
        }
        let rejected = crate::transport::rejected_credential(response.status, &response.body);
        if rejected && hashes.is_some() {
            self.credentials.reject(&token);
            return Err(crate::AuthError::Rejected.into());
        }
        if !rejected && !(200..300).contains(&response.status) {
            bail!(
                "{}",
                response
                    .message
                    .unwrap_or_else(|| format!("session logout failed (HTTP {})", response.status))
            );
        }
        if hashes.is_none() {
            self.credentials
                .revoke(&token)
                .context("Discord session revoked, but the stored token could not be removed")?;
        }
        Ok(())
    }
}
