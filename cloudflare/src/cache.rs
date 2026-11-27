use futures::lock::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};
use std::hash::{DefaultHasher, Hash, Hasher};
use worker::{Date, DurableObject, Env, Method, Request, Response, Result, State, durable_object};

// Each object is addressed by a digest of the caller's Discord token. A token change
// therefore selects a new object and cannot reuse the old account's cached reads.
const TTL_MS: i64 = 15_000;
const MAX_KEY_BYTES: usize = 16 * 1024;
const MAX_VALUE_BYTES: usize = 256 * 1024;
const MAX_ROWS: i64 = 256;

#[derive(Deserialize)]
struct ReadRequest {
    name: String,
    args: Value,
}

#[derive(Deserialize)]
struct Cached {
    value: String,
}

#[durable_object(fetch)]
pub struct AccountReads {
    state: State,
    env: Env,
    // Identical requests share a lock; unrelated reads can fetch concurrently.
    reads: [Mutex<()>; 32],
}

impl DurableObject for AccountReads {
    fn new(state: State, env: Env) -> Self {
        Self {
            state,
            env,
            reads: std::array::from_fn(|_| Mutex::new(())),
        }
    }

    async fn fetch(&self, mut request: Request) -> Result<Response> {
        if request.method() != Method::Post {
            return Response::from_json(&json!({"error": "POST required"}));
        }
        let authorization = request.headers().get("Authorization")?.unwrap_or_default();
        let Some(token) = authorization
            .strip_prefix("Bearer ")
            .filter(|token| !token.is_empty())
        else {
            return Response::from_json(&json!({"error": "missing credential"}));
        };
        let input: ReadRequest = match request.json().await {
            Ok(input) => input,
            Err(_) => return Response::from_json(&json!({"error": "invalid request"})),
        };
        // JSON serialization keeps name and arguments structurally separate, so
        // distinct requests cannot collide through delimiter ambiguity.
        let key = serde_json::to_string(&(&input.name, &input.args))
            .map_err(|error| worker::Error::RustError(error.to_string()))?;
        if key.len() > MAX_KEY_BYTES {
            return Response::from_json(&json!({"error": "request too large"}));
        }
        if input.name == "discord_unread" && crate::inbox_enabled(&self.env) {
            use sha2::{Digest, Sha256};
            use subtle::ConstantTimeEq;
            let configured = self.env.secret("DISCORD_TOKEN")?.to_string();
            if !bool::from(
                Sha256::digest(token.as_bytes()).ct_eq(&Sha256::digest(configured.as_bytes())),
            ) {
                return Response::from_json(&json!({"error":"account credential changed"}));
            }
            return match crate::inbox_read(&self.env, input.name, input.args).await {
                Ok(value) => Response::from_json(&json!({"data":value})),
                Err(error) => Response::from_json(&json!({"error":error})),
            };
        }
        // Only the account profile is independent of guild/channel access.
        // Legacy rows predate the inbox ACL fence and cannot authorize a read.
        if input.name != "discord_get_account" {
            return match crate::discord::read(&input.name, &input.args, token).await {
                Ok(value) => Response::from_json(&json!({"data":value})),
                Err(error) => Response::from_json(&json!({"error":error})),
            };
        }
        let mut hash = DefaultHasher::new();
        key.hash(&mut hash);
        let _guard = self.reads[hash.finish() as usize % self.reads.len()]
            .lock()
            .await;
        let sql = self.state.storage().sql();
        sql.exec("CREATE TABLE IF NOT EXISTS reads (key TEXT PRIMARY KEY, value TEXT NOT NULL, expires INTEGER NOT NULL)", None)?;
        let now = Date::now().as_millis() as i64;
        let rows: Vec<Cached> = sql
            .exec(
                "SELECT value FROM reads WHERE key = ? AND expires > ?",
                vec![key.clone().into(), now.into()],
            )?
            .to_array()?;
        if let Some(cached) = rows.first()
            && let Ok(value) = serde_json::from_str::<Value>(&cached.value)
        {
            return Response::from_json(&json!({"data":value}));
        }
        match crate::discord::read(&input.name, &input.args, token).await {
            Ok(value) => {
                let serialized = serde_json::to_string(&value)
                    .map_err(|error| worker::Error::RustError(error.to_string()))?;
                if serialized.len() <= MAX_VALUE_BYTES {
                    let expires = Date::now().as_millis() as i64 + TTL_MS;
                    sql.exec("DELETE FROM reads WHERE expires <= ?", vec![now.into()])?;
                    sql.exec(
                        "INSERT OR REPLACE INTO reads (key, value, expires) VALUES (?, ?, ?)",
                        vec![key.into(), serialized.into(), expires.into()],
                    )?;
                    sql.exec(
                        "DELETE FROM reads WHERE key IN (SELECT key FROM reads ORDER BY expires DESC LIMIT -1 OFFSET ?)",
                        vec![MAX_ROWS.into()],
                    )?;
                }
                Response::from_json(&json!({"data": value}))
            }
            Err(error) => Response::from_json(&json!({"error": error})),
        }
    }
}
