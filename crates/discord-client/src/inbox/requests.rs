//! Share one outstanding REST history request between identical foreground
//! reads and preload jobs. Results only live as long as the waiting callers.
use super::model::Raw;
use anyhow::Result;
use std::{
    collections::HashMap,
    future::{Future, poll_fn},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    task::{Poll, Waker},
};

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) struct PageKey {
    pub session: i64,
    pub access: i64,
    pub channel: u64,
    pub before: Option<u64>,
    pub limit: usize,
}

#[derive(Default)]
pub(super) struct Requests(Mutex<HashMap<PageKey, Arc<Mutex<Pending>>>>);

#[derive(Default)]
struct Pending {
    result: Option<Result<Arc<Raw>, String>>,
    waiters: Vec<Waker>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Requests {
    pub(super) async fn share(
        &self,
        key: PageKey,
        fetch: impl Future<Output = Result<Raw>>,
    ) -> Result<Arc<Raw>> {
        let (pending, leader) = {
            use std::collections::hash_map::Entry;
            match lock(&self.0).entry(key) {
                Entry::Occupied(entry) => (entry.get().clone(), false),
                Entry::Vacant(slot) => {
                    let pending = Arc::new(Mutex::new(Pending::default()));
                    slot.insert(pending.clone());
                    (pending, true)
                }
            }
        };
        if leader {
            let guard = Leader {
                requests: self,
                key,
                pending: &pending,
            };
            let result = fetch.await.map(Arc::new).map_err(|e| e.to_string());
            lock(&pending).result = Some(result.clone());
            drop(guard);
            return result.map_err(anyhow::Error::msg);
        }
        poll_fn(|cx| {
            let mut state = lock(&pending);
            if let Some(result) = &state.result {
                return Poll::Ready(result.clone().map_err(anyhow::Error::msg));
            }
            if !state.waiters.iter().any(|w| w.will_wake(cx.waker())) {
                state.waiters.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await
    }
}

struct Leader<'a> {
    requests: &'a Requests,
    key: PageKey,
    pending: &'a Mutex<Pending>,
}

impl Drop for Leader<'_> {
    fn drop(&mut self) {
        lock(&self.requests.0).remove(&self.key);
        let waiters = {
            let mut state = lock(self.pending);
            state
                .result
                .get_or_insert_with(|| Err("shared history request was interrupted".into()));
            std::mem::take(&mut state.waiters)
        };
        for waiter in waiters {
            waiter.wake();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::pending, task::Context};
    #[test]
    fn matching_waiter_observes_cancellation_without_sending() {
        let requests = Requests::default();
        let key = PageKey {
            session: 1,
            access: 3,
            channel: 2,
            before: None,
            limit: 25,
        };
        let mut first = Box::pin(requests.share(key, pending()));
        let mut second = Box::pin(requests.share(key, async { panic!("duplicate fetch") }));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert!(second.as_mut().poll(&mut cx).is_pending());
        drop(first);
        assert!(matches!(second.as_mut().poll(&mut cx), Poll::Ready(Err(_))));
        assert!(lock(&requests.0).is_empty());
    }
}
