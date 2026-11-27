//! Native password, code-based MFA and one-time ticket login.
//! <https://docs.discord.food/authentication#login-account>

use anyhow::{Context, Result, bail};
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

impl Discord {
    /// The caller collects the password and verification code locally.
    pub async fn login_with_password(
        &self,
        login: &str,
        password: &str,
        select_method: impl FnOnce(&[&str]) -> Result<String>,
        read_code: impl FnOnce() -> Result<String>,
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
            if methods.is_empty() {
                bail!("this account requires a different authenticator; use QR login");
            }
            let method = select_method(&methods)?;
            if !methods.contains(&method.as_str()) {
                bail!(
                    "choose one of the offered MFA methods: {}",
                    methods.join(", ")
                );
            }
            if method == "sms" {
                let ticket = response["ticket"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .context("Discord returned no MFA ticket")?;
                http.post("/auth/mfa/sms/send", &json!({"ticket":ticket}))
                    .await?;
            }
            let body = mfa_body(&response, &read_code()?)?;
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
