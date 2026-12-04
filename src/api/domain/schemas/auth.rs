#[forklaunch_core::contract::schema(unknown_fields = "deny")]
#[derive(Clone)]
pub struct LoginRequest {
    #[field(max_length = 254)]
    pub email: String,
    #[field(max_length = 1024)]
    pub password: String,
    /// Six-digit authenticator code; required once two-factor sign-in is enabled.
    #[field(optional, max_length = 12)]
    pub totp: forklaunch_core::contract::schema::Optional<String>,
}

#[forklaunch_core::contract::schema]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionUser {
    pub id: String,
    pub email: String,
    pub full_name: String,
    pub role: String,
    pub mfa_enabled: bool,
}

#[forklaunch_core::contract::schema]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ok {
    pub ok: bool,
}

/// Returned once, when enrolment starts. The secret is stored encrypted and
/// only becomes active after `MfaCode` confirms the authenticator works.
#[forklaunch_core::contract::schema]
#[derive(Clone)]
pub struct MfaEnrolment {
    pub secret: String,
    pub otpauth_url: String,
}

#[forklaunch_core::contract::schema(unknown_fields = "deny")]
#[derive(Clone)]
pub struct MfaCode {
    #[field(max_length = 12)]
    pub code: String,
}

/// A signed-in user changing their own password.
#[forklaunch_core::contract::schema(unknown_fields = "deny")]
#[derive(Clone)]
pub struct ChangePassword {
    #[field(max_length = 1024)]
    pub current_password: String,
    #[field(min_length = 12, max_length = 1024)]
    pub new_password: String,
}

/// Everything LoanDesk holds about the signed-in staff member, as JSON: their
/// account, open sessions, the applications they created or decided, and
/// what they did (their audit entries, newest first). Borrower data is not in
/// it; an application's own export holds that.
#[forklaunch_core::contract::schema]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountExport {
    pub exported_at:
        forklaunch_core::contract::datetime::DateTime<forklaunch_core::contract::datetime::Utc>,
    pub account: AccountRecord,
    /// Expiry of each session that is still open.
    pub open_sessions: Vec<
        forklaunch_core::contract::datetime::DateTime<forklaunch_core::contract::datetime::Utc>,
    >,
    pub applications: Vec<ApplicationLink>,
    pub activity: Vec<super::users::AuditEntry>,
    /// True when there were more than `MAX_EXPORTED_ACTIVITY` entries and only
    /// the newest are included.
    pub activity_truncated: bool,
}

#[forklaunch_core::contract::schema]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountRecord {
    pub id: String,
    pub email: String,
    pub full_name: String,
    pub role: String,
    pub mfa_enabled: bool,
    pub created_at:
        forklaunch_core::contract::datetime::DateTime<forklaunch_core::contract::datetime::Utc>,
    pub last_login_at: Option<
        forklaunch_core::contract::datetime::DateTime<forklaunch_core::contract::datetime::Utc>,
    >,
    pub password_changed_at: Option<
        forklaunch_core::contract::datetime::DateTime<forklaunch_core::contract::datetime::Utc>,
    >,
}

/// An application the person created or decided: its id and reference only.
#[forklaunch_core::contract::schema]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationLink {
    pub id: String,
    pub reference: String,
    /// `created` or `decided`.
    pub relation: String,
}
