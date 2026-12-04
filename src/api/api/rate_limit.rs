//! Request rate limits.
//!
//! Three limits, each a token bucket that refills continuously:
//!
//! - sign-in attempts per client address (`RATE_LIMIT_LOGIN_PER_MINUTE`),
//!   beside the per-account lockout in `AuthService::login`;
//! - every signed-in request per user (`RATE_LIMIT_REQUESTS_PER_MINUTE`);
//! - the expensive operations per user (`RATE_LIMIT_EXPENSIVE_PER_MINUTE`):
//!   search, export, SSN reveal, document grants, password hashing, the
//!   access review ([`EXPENSIVE_OPERATIONS`]).
//!
//! A refused request gets 429 and is logged as the named event `rate_limited`.
//!
//! Buckets are rows in PostgreSQL (`rate_limit_buckets`, migration 0020), not
//! memory: every API instance takes from the same bucket, so a caller gets the
//! same allowance however many instances serve them, and a restart does not
//! hand out a fresh one. Taking a token is one statement (an upsert that
//! refills and spends in the same row update), so two instances cannot both
//! spend the last token. Rows hold a keyed HMAC of the caller, not the user id
//! or address itself (`Vault::rate_limit_caller`). The limit that must hold
//! per account, five wrong passwords, is kept on the user row
//! (`AuthService::login`).
use crate::{
    error::{Result, storage},
    persistence::Db,
};

/// Route names (as declared in the contracts) that cost noticeably more than
/// a lookup: they scan, decrypt many fields, sign storage grants or hash a
/// password. `http.rs` checks that every name here is a real route.
pub const EXPENSIVE_OPERATIONS: [&str; 13] = [
    "Search Applications",
    "Export Application",
    "Export My Data",
    "Reveal Owner SSN",
    "Request Document Upload",
    "Complete Document Upload",
    "Send Document Content",
    "Download Document",
    "Read Document Content",
    "Create User",
    "Change Password",
    "Access Review",
    "Record Access Review",
];

/// Refills the bucket for the time since it was last counted, takes one
/// token when at least one is there, and returns the row only then. `$4` is
/// the capacity and the refill per minute. A first request inserts a full
/// bucket less the token it takes.
pub const TAKE_TOKEN: &str = "INSERT INTO rate_limit_buckets AS bucket (tenant_id, limiter, caller, tokens, updated_at)
     VALUES ($1, $2, $3, $4 - 1, now())
     ON CONFLICT (tenant_id, limiter, caller) DO UPDATE
        SET tokens = LEAST($4, bucket.tokens + EXTRACT(EPOCH FROM now() - bucket.updated_at)::float8 * $4 / 60.0) - 1,
            updated_at = now()
      WHERE bucket.tenant_id = $1
        AND LEAST($4, bucket.tokens + EXTRACT(EPOCH FROM now() - bucket.updated_at)::float8 * $4 / 60.0) >= 1
     RETURNING tokens";

/// A token bucket per caller, kept in the database: `per_minute` requests may
/// be made at once, and the allowance refills at `per_minute` per minute.
#[derive(Debug, Clone, Copy)]
pub struct RateLimiter {
    name: &'static str,
    per_minute: u32,
}

impl RateLimiter {
    pub const fn new(name: &'static str, per_minute: u32) -> Self {
        Self { name, per_minute }
    }

    pub const fn name(&self) -> &'static str {
        self.name
    }

    /// Takes one token for `caller`. `Ok(false)` when the bucket is empty.
    pub async fn allow(&self, db: &Db, caller: &str) -> Result<bool> {
        let key = db.vault().rate_limit_caller(caller)?;
        let mut tx = db.tx().await?;
        let taken: Option<f64> = sqlx::query_scalar(TAKE_TOKEN)
            .bind(db.tenant().to_string())
            .bind(self.name)
            .bind(key)
            .bind(f64::from(self.per_minute.max(1)))
            .fetch_optional(&mut *tx)
            .await
            .map_err(storage("take rate-limit token"))?;
        tx.commit().await.map_err(storage("take rate-limit token"))?;
        Ok(taken.is_some())
    }
}

/// The address the nearest proxy saw: the last entry of `X-Forwarded-For`
/// (the web container sets the header to the peer address, replacing whatever
/// the client sent). Reduced to characters an address can contain, so nothing
/// else a client sends can reach a log line or grow the bucket table.
pub fn client_address(forwarded_for: Option<&str>) -> String {
    let last = forwarded_for.and_then(|value| value.rsplit(',').next()).unwrap_or("").trim();
    let valid = !last.is_empty()
        && last.len() <= 45
        && last.bytes().all(|b| b.is_ascii_hexdigit() || b == b'.' || b == b':');
    if valid { last.to_owned() } else { "direct".to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_taken_in_one_statement_on_the_shared_table() {
        // One statement refills and spends, so concurrent instances cannot
        // both take the last token, and it is the only place a bucket changes.
        assert!(TAKE_TOKEN.starts_with("INSERT INTO rate_limit_buckets"));
        assert!(TAKE_TOKEN.contains("ON CONFLICT (tenant_id, limiter, caller) DO UPDATE"));
        assert!(TAKE_TOKEN.contains(">= 1"));
        assert!(TAKE_TOKEN.contains("RETURNING tokens"));
        assert_eq!(TAKE_TOKEN.matches(';').count(), 0);
        let limiter = RateLimiter::new("login", 60);
        assert_eq!(limiter.name(), "login");
    }

    #[test]
    fn the_client_address_is_the_proxy_supplied_one_and_nothing_else() {
        assert_eq!(client_address(Some("198.51.100.4")), "198.51.100.4");
        assert_eq!(client_address(Some("10.0.0.1, 198.51.100.4")), "198.51.100.4");
        assert_eq!(client_address(Some("2001:db8::1")), "2001:db8::1");
        assert_eq!(client_address(Some("Eleanor Whitfield")), "direct");
        assert_eq!(client_address(Some("")), "direct");
        assert_eq!(client_address(None), "direct");
    }
}
