//! Retry timing (SPECIFICATION.md, "Pagination and network defaults").
//!
//! Reads retry on timeouts, transient connection failures, and HTTP 429, 500,
//! 502, 503, or 504. Waits use jittered exponential backoff from 250 ms,
//! capped at 5 seconds, unless the server sends a valid `Retry-After` of at
//! most 60 seconds. A longer requested wait is a rate-limit failure.

use std::time::{Duration, SystemTime};

pub const BACKOFF_BASE: Duration = Duration::from_millis(250);
pub const BACKOFF_CAP: Duration = Duration::from_secs(5);
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);

/// Statuses worth retrying for a read.
pub fn is_retryable_status(status: u16) -> bool {
    matches!(status, 429 | 500 | 502 | 503 | 504)
}

/// The wait before retry number `retry` (0 for the first retry), with
/// `jitter` in `[0, 1)`. The delay is the exponential step scaled into its
/// upper half, so it never collapses to zero and never exceeds the cap.
pub fn backoff(retry: u32, jitter: f64) -> Duration {
    let step = BACKOFF_BASE
        .checked_mul(1 << retry.min(16))
        .map_or(BACKOFF_CAP, |step| step.min(BACKOFF_CAP));
    step.mul_f64(0.5 + 0.5 * jitter.clamp(0.0, 1.0))
}

/// What a `Retry-After` header asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryAfter {
    /// Wait this long, then retry.
    Wait(Duration),
    /// The server asked for longer than the CLI will wait.
    TooLong(Duration),
}

/// Parse `Retry-After` as delay seconds or an HTTP date. Returns `None` for a
/// missing or invalid value, which falls back to backoff.
pub fn parse_retry_after(value: &str, now: SystemTime) -> Option<RetryAfter> {
    let value = value.trim();
    let wait = if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        // An out-of-range number of seconds is still a very long wait.
        Duration::from_secs(value.parse().unwrap_or(u64::MAX))
    } else {
        let date = httpdate::parse_http_date(value).ok()?;
        date.duration_since(now).unwrap_or(Duration::ZERO)
    };
    Some(if wait > MAX_RETRY_AFTER {
        RetryAfter::TooLong(wait)
    } else {
        RetryAfter::Wait(wait)
    })
}

/// A jitter value in `[0, 1)` from the standard library's per-process random
/// hash keys, avoiding a random-number dependency.
pub fn jitter() -> f64 {
    use std::collections::hash_map::RandomState;
    use std::hash::BuildHasher;
    let bits = RandomState::new().hash_one(SystemTime::now());
    (bits >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retryable_statuses_match_specification() {
        let retryable: Vec<u16> = (100..600).filter(|s| is_retryable_status(*s)).collect();
        assert_eq!(retryable, [429, 500, 502, 503, 504]);
    }

    #[test]
    fn backoff_doubles_within_jitter_bounds_and_caps() {
        let ms = |d: Duration| d.as_millis();
        assert_eq!(ms(backoff(0, 0.0)), 125);
        assert_eq!(ms(backoff(0, 1.0)), 250);
        assert_eq!(ms(backoff(1, 0.0)), 250);
        assert_eq!(ms(backoff(1, 1.0)), 500);
        assert_eq!(ms(backoff(4, 1.0)), 4000);
        assert_eq!(backoff(5, 1.0), BACKOFF_CAP);
        assert_eq!(backoff(40, 1.0), BACKOFF_CAP);
        assert_eq!(backoff(u32::MAX, 0.0), BACKOFF_CAP / 2);
    }

    #[test]
    fn jitter_is_a_unit_fraction() {
        for _ in 0..100 {
            let value = jitter();
            assert!((0.0..1.0).contains(&value), "{value}");
        }
    }

    #[test]
    fn retry_after_accepts_seconds() {
        let now = SystemTime::now();
        assert_eq!(
            parse_retry_after("7", now),
            Some(RetryAfter::Wait(Duration::from_secs(7)))
        );
        assert_eq!(
            parse_retry_after(" 60 ", now),
            Some(RetryAfter::Wait(MAX_RETRY_AFTER))
        );
        assert_eq!(
            parse_retry_after("61", now),
            Some(RetryAfter::TooLong(Duration::from_secs(61)))
        );
        assert!(matches!(
            parse_retry_after("99999999999999999999999", now),
            Some(RetryAfter::TooLong(_))
        ));
    }

    #[test]
    fn retry_after_accepts_http_dates() {
        let now = httpdate::parse_http_date("Sun, 06 Nov 1994 08:49:37 GMT").unwrap();
        assert_eq!(
            parse_retry_after("Sun, 06 Nov 1994 08:49:47 GMT", now),
            Some(RetryAfter::Wait(Duration::from_secs(10)))
        );
        assert_eq!(
            parse_retry_after("Sun, 06 Nov 1994 08:00:00 GMT", now),
            Some(RetryAfter::Wait(Duration::ZERO))
        );
        assert_eq!(
            parse_retry_after("Sun, 06 Nov 1994 09:49:37 GMT", now),
            Some(RetryAfter::TooLong(Duration::from_secs(3600)))
        );
    }

    #[test]
    fn invalid_retry_after_is_ignored() {
        let now = SystemTime::now();
        for value in ["", "-1", "1.5", "soon"] {
            assert_eq!(parse_retry_after(value, now), None, "{value:?}");
        }
    }
}
