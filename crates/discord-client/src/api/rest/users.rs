use super::Query;
use anyhow::Result;

use crate::{Discord, model::User};

impl Discord {
    pub async fn whoami(&self) -> Result<User> {
        let user = self.get("/users/@me", &Query::new()).await?;
        Ok(User::from(&user))
    }
}
