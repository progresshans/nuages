//! One fixed-window counter per authenticated actor and operation. A router
//! owns its counters. No state is shared with login or another app instance.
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

#[derive(Default)]
struct Counters {
    active: HashMap<i64, (Instant, u32)>,
    order: VecDeque<(Instant, i64)>,
}

impl Limiter {
    pub fn new(requests: u32, window: Duration) -> Self {
        Self {
            requests,
            window,
            counters: Default::default(),
        }
    }

    pub fn admit(&self, actor: i64) -> Result<()> {
        let mut counters = self.counters.lock().map_err(|_| Error::Unavailable)?;
        counters.admit(actor, self.requests, self.window, Instant::now())
    }
}

impl Counters {
    fn admit(&mut self, actor: i64, requests: u32, window: Duration, now: Instant) -> Result<()> {
        // Windows never slide. Under the operation's lock their start times
        // are ordered, so only expired accounts need to be visited.
        while let Some(&(start, id)) = self.order.front()
            && now.duration_since(start) >= window
        {
            self.order.pop_front();
            self.active.remove(&id);
        }
        let (start, count) = self.active.entry(actor).or_insert_with(|| {
            self.order.push_back((now, actor));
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
        counters.admit(1, 1, window, start)?;
        assert!(matches!(
            counters.admit(1, 1, window, start),
            Err(Error::RateLimited(2))
        ));
        let later = start + Duration::from_secs(1);
        counters.admit(2, 1, window, later)?;
        assert!(matches!(
            counters.admit(1, 1, window, later),
            Err(Error::RateLimited(1))
        ));
        counters.admit(1, 1, window, start + window)?;
        assert!(matches!(
            counters.admit(2, 1, window, start + window),
            Err(Error::RateLimited(1))
        ));
        counters.admit(3, 1, window, start + window * 2)?;
        assert!(!counters.active.contains_key(&1) && !counters.active.contains_key(&2));
        Ok(())
    }
}
