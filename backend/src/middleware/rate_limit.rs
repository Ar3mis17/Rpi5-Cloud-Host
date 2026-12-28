//! Limits how fast passwords and recovery links can be tried.
//!
//! Counted in memory: there is one server process, and a restart only forgets the last
//! minute.

use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, Ipv6Addr},
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::{
    extract::{FromRequestParts, Request, State},
    http::StatusCode,
    middleware::Next,
    response::Response,
};
use shared::error_code;

use crate::{
    errors::{AppError, AppResult},
    extract::Client,
    state::AppState,
};

pub struct RateLimiter {
    attempts: usize,
    window: Duration,
    seen: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl RateLimiter {
    pub fn new(attempts: usize, window: Duration) -> Self {
        Self {
            attempts,
            window,
            seen: Mutex::new(HashMap::new()),
        }
    }

    /// Counts one attempt. Refused attempts are not counted, so waiting always helps.
    pub fn check(&self, key: impl Into<String>) -> AppResult<()> {
        self.check_at(key.into(), Instant::now()).map_err(|wait| {
            // Rounded up, so that retrying after exactly this time succeeds.
            let seconds = wait.as_secs() + 1;
            AppError::new(
                StatusCode::TOO_MANY_REQUESTS,
                error_code::RATE_LIMITED,
                format!("Too many attempts. Try again in {seconds} seconds."),
            )
            .with_retry_after(seconds)
        })
    }

    fn check_at(&self, key: String, now: Instant) -> Result<(), Duration> {
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if seen.len() >= 1000 && !seen.contains_key(&key) {
            seen.retain(|_, times| {
                times
                    .back()
                    .is_some_and(|last| now.duration_since(*last) < self.window)
            });
        }
        let times = seen.entry(key).or_default();
        while times
            .front()
            .is_some_and(|first| now.duration_since(*first) >= self.window)
        {
            times.pop_front();
        }
        if times.len() >= self.attempts {
            return Err(self.window - now.duration_since(times[0]));
        }
        times.push_back(now);
        Ok(())
    }
}

/// For everything that can be tried without being signed in.
pub async fn limit_by_address(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> AppResult<Response> {
    let (mut parts, body) = request.into_parts();
    let Ok(client) = Client::from_request_parts(&mut parts, &state).await;
    state
        .limiter
        .check(format!("address:{}", network_of(client.ip)))?;
    Ok(next.run(Request::from_parts(parts, body)).await)
}

/// One customer usually has a whole /64 of IPv6 addresses to choose from.
fn network_of(ip: Option<IpAddr>) -> String {
    match ip {
        None => "unknown".into(),
        Some(IpAddr::V4(ip)) => ip.to_string(),
        Some(IpAddr::V6(ip)) => {
            let [a, b, c, d, ..] = ip.segments();
            format!("{}/64", Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliding_window_per_key() {
        let limiter = RateLimiter::new(3, Duration::from_secs(60));
        let start = Instant::now();
        let at =
            |key: &str, seconds| limiter.check_at(key.into(), start + Duration::from_secs(seconds));
        assert!(at("a", 0).is_ok() && at("a", 10).is_ok() && at("a", 20).is_ok());
        assert_eq!(at("a", 30), Err(Duration::from_secs(30)));
        assert!(at("b", 30).is_ok());
        // The first attempt has left the window, the second has not.
        assert!(at("a", 60).is_ok());
        assert_eq!(at("a", 61), Err(Duration::from_secs(9)));
    }

    #[test]
    fn idle_keys_are_forgotten() {
        let limiter = RateLimiter::new(3, Duration::from_secs(60));
        let start = Instant::now();
        for index in 0..1000 {
            limiter.check_at(format!("{index}"), start).unwrap();
        }
        limiter
            .check_at("late".into(), start + Duration::from_secs(61))
            .unwrap();
        assert_eq!(limiter.seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn ipv6_neighbours_share_a_limit() {
        let network = |ip: &str| network_of(Some(ip.parse().unwrap()));
        assert_eq!(network("2001:db8:1:2::1"), network("2001:db8:1:2:ffff::9"));
        assert_ne!(network("2001:db8:1:2::1"), network("2001:db8:1:3::1"));
        assert_ne!(network("192.0.2.1"), network("192.0.2.2"));
    }
}
