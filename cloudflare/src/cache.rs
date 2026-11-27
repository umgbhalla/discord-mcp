//! Retired read cache. No route addresses this object any more: every hosted
//! read goes through the shared tools, and the inbox has its own object. The
//! class stays exported only because a deployed Durable Object class cannot be
//! dropped without a `deleted_classes` migration, which is an owner-approved
//! deploy step (docs/target/PROGRESS.md, D1).

use worker::{DurableObject, Env, Request, Response, Result, State, durable_object};

#[durable_object(fetch)]
pub struct AccountReads;

impl DurableObject for AccountReads {
    fn new(_: State, _: Env) -> Self {
        Self
    }

    async fn fetch(&self, _: Request) -> Result<Response> {
        Response::error("this read cache is retired", 410)
    }
}
