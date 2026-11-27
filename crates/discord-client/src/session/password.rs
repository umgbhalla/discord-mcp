//! Native password, code-based MFA and one-time ticket login.
//! <https://docs.discord.food/authentication#login-account>

use anyhow::{Context, Result, bail};
use rsa::rand_core::{OsRng, RngCore};
use serde_json::{Value, json};

use crate::{Discord, credentials, transport::LoginHttp};

fn login_token(body: &Value) -> Result<String> {
    if body["required_actions"]
        .as_array()
        .is_some_and(|actions| !actions.is_empty())
    {
        bail!("complete the required account actions in Discord before logging in");
    }
    credentials::clean(
        body["token"]
            .as_str()
            .context("Discord returned no login token")?,
    )
}

fn mfa_body(response: &Value, code: &str) -> Result<Value> {
    let ticket = response["ticket"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("Discord returned no MFA ticket")?;
    if code.trim().is_empty() {
        bail!("enter a verification code");
    }
    let mut body = json!({"ticket":ticket, "code":code});
    if let Some(id) = response["login_instance_id"].as_str() {
        body["login_instance_id"] = json!(id);
    }
    Ok(body)
}

pub(super) async fn mfa_input(
    http: &LoginHttp,
    methods: &[&str],
    ticket: &str,
    mut ask: impl FnMut(&str, bool) -> Result<String>,
) -> Result<(String, String)> {
    if methods.is_empty() {
        bail!("this account requires a different authenticator; continue in Discord");
    }
    let method = ask(
        &format!("Choose a verification method ({})", methods.join(", ")),
        false,
    )?;
    if !methods.contains(&method.as_str()) {
        bail!(
            "choose one of the offered MFA methods: {}",
            methods.join(", ")
        );
    }
    if method == "sms" {
        http.post("/auth/mfa/sms/send", &json!({"ticket":ticket}))
            .await?;
    }
    let label = if method == "password" {
        "Account password"
    } else {
        "Verification code"
    };
    let code = ask(label, true)?;
    if code.is_empty() {
        bail!("enter the requested verification");
    }
    Ok((method, code))
}

impl Discord {
    /// The caller collects the password and verification code locally.
    pub async fn login_with_password(
        &self,
        login: &str,
        password: &str,
        ask: impl FnMut(&str, bool) -> Result<String>,
    ) -> Result<String> {
        let generation = self.credentials.begin_login()?;
        if login.trim().is_empty() || !(8..=72).contains(&password.chars().count()) {
            bail!("enter an email or phone number and an 8 to 72 character password");
        }
        let http = LoginHttp::new()?;
        let mut response = http
            .post(
                "/auth/login",
                &json!({"login":login.trim(),"password":password}),
            )
            .await?;
        if response["mfa"].as_bool() == Some(true) {
            let methods: Vec<_> = ["totp", "sms", "backup"]
                .into_iter()
                .filter(|key| response[*key].as_bool() == Some(true))
                .collect();
            let ticket = response["ticket"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("Discord returned no MFA ticket")?;
            let (method, code) = mfa_input(&http, &methods, ticket, ask).await?;
            let body = mfa_body(&response, &code)?;
            response = http.post(&format!("/auth/mfa/{method}"), &body).await?;
        }
        super::finish(
            &self.transport,
            &self.credentials,
            generation,
            login_token(&response)?,
        )
        .await
    }

    /// Creates a single-use handoff for another native client on the same IP.
    pub async fn create_login_handoff(&self) -> Result<String> {
        let (generation, token) = self.credentials.snapshot();
        let token = token.ok_or(crate::AuthError::NotLoggedIn)?;
        let key = format!("{:016x}{:016x}", OsRng.next_u64(), OsRng.next_u64());
        let reply = LoginHttp::new()?
            .post_once("/auth/handoff", &json!({"key":key}), Some(&token), None)
            .await?;
        if crate::transport::rejected_credential(reply.status, &reply.body) {
            self.credentials.reject(&token);
            return Err(crate::AuthError::Rejected.into());
        }
        if !(200..300).contains(&reply.status) {
            bail!(
                "{}",
                reply
                    .message
                    .unwrap_or_else(|| format!("Discord handoff failed (HTTP {})", reply.status))
            );
        }
        let ticket = reply.body["handoff_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("Discord returned no handoff ticket")?;
        self.credentials
            .with_generation(generation, || {
                json!({"key":key, "handoff_token":ticket}).to_string()
            })
            .context("login changed during the handoff")
    }

    pub async fn login_with_handoff(&self, handoff: &str) -> Result<String> {
        let generation = self.credentials.begin_login()?;
        let document: Value =
            serde_json::from_str(handoff).context("expected a Discord login handoff")?;
        let key = document["key"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("missing handoff key")?;
        let ticket = document["handoff_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .context("missing handoff ticket")?;
        let reply = LoginHttp::new()?
            .post(
                "/auth/handoff/exchange",
                &json!({"key":key,"handoff_token":ticket}),
            )
            .await?;
        super::finish(
            &self.transport,
            &self.credentials,
            generation,
            login_token(&reply)?,
        )
        .await
    }

    /// Consumes a one-time login ticket supplied by the account owner.
    pub async fn login_with_ticket(&self, ticket: &str) -> Result<String> {
        let generation = self.credentials.begin_login()?;
        let ticket = ticket.trim();
        if ticket.is_empty() {
            bail!("enter the one-time login ticket from Discord");
        }
        let response = LoginHttp::new()?
            .post("/auth/one-time-login", &json!({"ticket":ticket}))
            .await?;
        super::finish(
            &self.transport,
            &self.credentials,
            generation,
            login_token(&response)?,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_and_mfa_responses_are_distinct() {
        let challenge = json!({"mfa":true,"ticket":"challenge","login_instance_id":"instance"});
        assert!(login_token(&challenge).is_err());
        assert_eq!(
            mfa_body(&challenge, "012345").unwrap(),
            json!({"ticket":"challenge","login_instance_id":"instance","code":"012345"})
        );
        assert!(mfa_body(&json!({}), "111111").is_err());
        assert!(
            login_token(&json!({"token":"example","required_actions":["update_password"]}))
                .is_err()
        );
        assert_eq!(login_token(&json!({"token":"example"})).unwrap(), "example");
    }
}
