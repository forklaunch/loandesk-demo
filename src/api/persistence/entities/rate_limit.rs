//! Request rate-limit buckets, shared by every API instance.
use forklaunch_core::contract::datetime::{DateTime, Utc};
use forklaunch_core::persistence::compliance::ComplianceMetadata;

#[derive(Debug, ComplianceMetadata)]
#[compliance(entity = "RateLimitBucket")]
pub struct StoredRateLimitBucket {
    #[compliance(level = "none")]
    pub tenant_id: String,
    /// `login`, `requests`, `expensive` or `browser_errors`.
    #[compliance(level = "none")]
    pub limiter: String,
    /// Keyed HMAC of the user id or client address (`Vault::rate_limit_caller`);
    /// not reversible, so no address is stored.
    #[compliance(level = "none")]
    pub caller: String,
    #[compliance(level = "none")]
    pub tokens: f64,
    #[compliance(level = "none")]
    pub updated_at: DateTime<Utc>,
}
