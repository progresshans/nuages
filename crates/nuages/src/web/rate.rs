//! A protected operation counts per actor. An explicit guest form counts
//! per browser session across both transports. Each router owns its counters.
use crate::{Error, Result};
use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
    time::{Duration, Instant},
};

pub(super) struct Limiter {
    requests: u32,
    window: Duration,
    counters: Mutex<Counters>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Bucket {
    Actor(i64),
    Session([u8; 32]),
}

#[derive(Default)]
struct Counters {
    active: HashMap<Bucket, (Instant, u32)>,
    order: VecDeque<(Instant, Bucket)>,
}

impl Limiter {
    pub fn new(requests: u32, window: Duration) -> Self {
        Self {
            requests,
            window,
            counters: Default::default(),
        }
    }

    pub fn admit(&self, ctx: &super::Context) -> Result<()> {
        let key = if ctx.endpoint.service().is_some_and(|c| c.guest.is_some()) {
            Bucket::Session(ctx.session()?.rate_key())
        } else {
            Bucket::Actor(ctx.require_user()?.id)
        };
        let mut counters = self.counters.lock().map_err(|_| Error::Unavailable)?;
        counters.admit(key, self.requests, self.window, Instant::now())
    }
}

impl Counters {
    fn admit(&mut self, key: Bucket, requests: u32, window: Duration, now: Instant) -> Result<()> {
        // Windows never slide. Under the operation's lock their start times
        // are ordered, so only expired buckets need to be visited.
        while let Some(&(start, id)) = self.order.front()
            && now.duration_since(start) >= window
        {
            self.order.pop_front();
            self.active.remove(&id);
        }
        let (start, count) = self.active.entry(key).or_insert_with(|| {
            self.order.push_back((now, key));
            (now, 0)
        });
        if *count >= requests {
            let left = window.saturating_sub(now.duration_since(*start));
            let seconds = left
                .as_secs()
                .saturating_add(u64::from(left.subsec_nanos() != 0));
            return Err(Error::RateLimited(seconds.max(1)));
        }
        *count += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_denial_never_extends_the_window_and_idle_accounts_expire() -> Result<()> {
        let mut counters = Counters::default();
        let start = Instant::now();
        let window = Duration::from_millis(1800);
        counters.admit(Bucket::Actor(1), 1, window, start)?;
        assert!(matches!(
            counters.admit(Bucket::Actor(1), 1, window, start),
            Err(Error::RateLimited(2))
        ));
        let later = start + Duration::from_secs(1);
        counters.admit(Bucket::Actor(2), 1, window, later)?;
        assert!(matches!(
            counters.admit(Bucket::Actor(1), 1, window, later),
            Err(Error::RateLimited(1))
        ));
        counters.admit(Bucket::Actor(1), 1, window, start + window)?;
        assert!(matches!(
            counters.admit(Bucket::Actor(2), 1, window, start + window),
            Err(Error::RateLimited(1))
        ));
        counters.admit(Bucket::Actor(3), 1, window, start + window * 2)?;
        assert!(
            !counters.active.contains_key(&Bucket::Actor(1))
                && !counters.active.contains_key(&Bucket::Actor(2))
        );
        Ok(())
    }
}
