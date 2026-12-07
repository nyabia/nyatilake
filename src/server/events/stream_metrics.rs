use futures_util::{Stream, StreamExt};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

// Bound the number of account identifiers retained by a process, not its connections.
const MAX_ACCOUNTS: usize = 65_536;

#[derive(Default)]
struct State {
    connections: usize,
    accounts: HashMap<Arc<str>, usize>,
    untracked: usize,
}

#[derive(Default)]
struct Registry(Mutex<State>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub connections: i64,
    pub accounts: Option<i64>,
    pub peak: Option<i64>,
}

impl Registry {
    fn open(&self, account: &str) -> Guard<'_> {
        let mut state = self.0.lock().unwrap();
        state.connections += 1;
        let tracked = if let Some((key, _)) = state.accounts.get_key_value(account) {
            let key = Arc::clone(key);
            *state.accounts.get_mut(account).unwrap() += 1;
            Some(key)
        } else if state.accounts.len() < MAX_ACCOUNTS {
            let account = Arc::<str>::from(account);
            state.accounts.insert(account.clone(), 1);
            Some(account)
        } else {
            state.untracked += 1;
            None
        };
        Guard {
            registry: self,
            account: tracked,
        }
    }

    fn snapshot(&self) -> Snapshot {
        let state = self.0.lock().unwrap();
        let exact = state.untracked == 0;
        Snapshot {
            connections: state.connections.min(i64::MAX as usize) as i64,
            accounts: exact.then(|| state.accounts.len() as i64),
            peak: exact.then(|| {
                state
                    .accounts
                    .values()
                    .copied()
                    .max()
                    .unwrap_or(0)
                    .min(i64::MAX as usize) as i64
            }),
        }
    }
}

struct Guard<'a> {
    registry: &'a Registry,
    account: Option<Arc<str>>,
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let mut state = self.registry.0.lock().unwrap();
        state.connections -= 1;
        if let Some(account) = &self.account {
            let count = state.accounts.get_mut(account.as_ref()).unwrap();
            *count -= 1;
            if *count == 0 {
                state.accounts.remove(account.as_ref());
            }
        } else {
            state.untracked -= 1;
        }
    }
}
static REGISTRY: LazyLock<Registry> = LazyLock::new(Registry::default);

pub(crate) fn snapshot() -> Snapshot {
    REGISTRY.snapshot()
}

fn track<'a, S: Stream + 'a>(
    registry: &'a Registry,
    account: &str,
    stream: S,
) -> impl Stream<Item = S::Item> + 'a {
    let guard = registry.open(account);
    async_stream::stream! {
        let _guard = guard;
        futures_util::pin_mut!(stream);
        while let Some(item) = stream.next().await { yield item; }
    }
}

pub(super) fn connection<S: Stream + 'static>(
    account: &str,
    stream: S,
) -> impl Stream<Item = S::Item> {
    track(&REGISTRY, account, stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{stream, StreamExt};

    #[tokio::test]
    async fn stream_lifetimes_include_unpolled_and_release_on_completion_or_drop() {
        let registry = Registry::default();
        let unopened = track(&registry, "a", stream::pending::<()>());
        let other = track(&registry, "a", stream::iter([1]));
        let second_account = track(&registry, "b", stream::pending::<()>());
        assert_eq!(
            registry.snapshot(),
            Snapshot {
                connections: 3,
                accounts: Some(2),
                peak: Some(2)
            }
        );
        drop(unopened);
        futures_util::pin_mut!(other);
        assert_eq!(other.next().await, Some(1));
        assert_eq!(other.next().await, None);
        assert_eq!(
            registry.snapshot(),
            Snapshot {
                connections: 1,
                accounts: Some(1),
                peak: Some(1)
            }
        );
        drop(second_account);
        assert_eq!(
            registry.snapshot(),
            Snapshot {
                connections: 0,
                accounts: Some(0),
                peak: Some(0)
            }
        );
    }

    #[tokio::test]
    async fn cancellation_and_error_do_not_retain_account_or_connection() {
        let registry = Registry::default();
        let account = "private-account-marker";
        let mut failing = Box::pin(track(
            &registry,
            account,
            stream::iter([Err::<(), _>("failure")]),
        ));
        assert!(!format!("{:?}", registry.snapshot()).contains(account));
        assert_eq!(failing.next().await, Some(Err("failure")));
        drop(failing);
        assert_eq!(
            registry.snapshot(),
            Snapshot {
                connections: 0,
                accounts: Some(0),
                peak: Some(0)
            }
        );
        assert!(registry.0.lock().unwrap().accounts.is_empty());
    }

    #[test]
    fn overflow_hides_inexact_account_statistics_and_recovers() {
        let registry = Registry::default();
        let guards: Vec<_> = (0..MAX_ACCOUNTS)
            .map(|i| registry.open(&i.to_string()))
            .collect();
        let overflow = registry.open("overflow");
        assert_eq!(
            registry.snapshot(),
            Snapshot {
                connections: MAX_ACCOUNTS as i64 + 1,
                accounts: None,
                peak: None
            }
        );
        drop(overflow);
        assert_eq!(registry.snapshot().accounts, Some(MAX_ACCOUNTS as i64));
        drop(guards);
        assert_eq!(
            registry.snapshot(),
            Snapshot {
                connections: 0,
                accounts: Some(0),
                peak: Some(0)
            }
        );
    }
}
