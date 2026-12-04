//! Sign-in, sessions and two-factor enrolment.
use crate::{
    api::{
        policy::{COOKIE_NAME, CurrentUser},
        transport,
    },
    config::Settings,
    domain::{
        crypto,
        schemas::{
            auth::{
                AccountExport, AccountRecord, ApplicationLink, ChangePassword, LoginRequest,
                MfaEnrolment, Ok as OkBody, SessionUser,
            },
            users::AuditEntry,
        },
        services::MIN_PASSWORD_LEN,
        totp,
    },
    error::{AppError, Result, bad, storage},
    persistence::{Db, Disclosures},
};
use chrono::{DateTime, Utc};
use rand::RngCore;
use sqlx::Row;
use std::sync::Arc;
use uuid::Uuid;

const MAX_FAILED_LOGINS: i32 = 5;
/// Newest audit entries included in a person's own export.
pub const MAX_EXPORTED_ACTIVITY: i64 = 1000;
/// Applications listed in a person's own export.
const MAX_EXPORTED_APPLICATIONS: i64 = 1000;
const LOCKOUT_MINUTES: i32 = 15;
/// One answer for a wrong password, an unknown email and a wrong or missing
/// two-factor code, so the response never says which accounts exist.
const INVALID_LOGIN: &str = "Invalid email or password";

#[derive(Clone)]
pub struct AuthService {
    db: Db,
    settings: Settings,
    dummy_hash: Arc<String>,
}

fn unix_now() -> u64 {
    u64::try_from(Utc::now().timestamp()).unwrap_or(0)
}

/// The session cookie: never readable by scripts (`HttpOnly`), never sent
/// cross-site (`SameSite=Strict`), and `Secure` wherever the site is served
/// over HTTPS. `Settings::validate` refuses to start in production or as a
/// hosted demo unless `COOKIE_SECURE` is on, so only a laptop on plain HTTP
/// gets a cookie without it.
fn session_cookie(value: &str, max_age: i64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{COOKIE_NAME}={value}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{secure}")
}

impl AuthService {
    pub fn new(db: Db, settings: Settings) -> Result<Self> {
        let dummy_hash = crypto::hash_password("not-a-real-password")
            .map_err(storage("prepare password hasher"))?;
        Ok(Self { db, settings, dummy_hash: Arc::new(dummy_hash) })
    }

    fn cookie(&self, value: &str, max_age: i64) -> String {
        session_cookie(value, max_age, self.settings.cookie_secure)
    }

    /// Named, structured record of a refused action: who, what, on which record.
    pub fn log_denial(
        &self,
        user: &CurrentUser,
        action: &str,
        resource: Option<Uuid>,
        reason: &str,
    ) {
        tracing::warn!(
            event = "permission_denied",
            user_id = %user.id,
            role = %user.role,
            action,
            resource = %resource.map_or_else(|| "-".to_owned(), |id| id.to_string()),
            reason,
            request_id = %transport::request_id(),
            "permission denied"
        );
    }

    pub async fn resolve_session(&self, token: &str) -> Result<Option<CurrentUser>> {
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let hash = crypto::sha256_hex(token);
        let mut tx = self.db.tx().await?;
        let row = sqlx::query(
            "SELECT u.id, u.email, u.full_name, u.role,
                    EXISTS (SELECT 1 FROM user_mfa m WHERE m.user_id = u.id AND m.confirmed_at IS NOT NULL) AS mfa_enabled
             FROM sessions s JOIN users u ON u.id = s.user_id
             WHERE s.token_hash = $1 AND s.expires_at > now() AND u.disabled_at IS NULL",
        )
        .bind(&hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(storage("resolve session"))?;
        tx.commit().await.map_err(storage("resolve session"))?;
        Ok(row.map(|row| CurrentUser {
            id: row.get("id"),
            email: row.get("email"),
            full_name: row.get("full_name"),
            role: row.get("role"),
            mfa_enabled: row.get("mfa_enabled"),
            session_hash: hash,
        }))
    }

    pub async fn login(&self, input: LoginRequest) -> Result<SessionUser> {
        let email = input.email.trim().to_lowercase();
        if email.is_empty()
            || email.len() > 254
            || input.password.is_empty()
            || input.password.len() > 1024
        {
            return Err(bad("Email and password are required"));
        }
        let mut tx = self.db.tx().await?;
        let found = sqlx::query(
            "SELECT u.id, u.full_name, u.role, u.password_hash, u.locked_until, u.disabled_at,
                    (SELECT m.secret_ciphertext FROM user_mfa m
                      WHERE m.user_id = u.id AND m.confirmed_at IS NOT NULL) AS mfa_secret
             FROM users u WHERE u.email = $1 FOR UPDATE",
        )
        .bind(&email)
        .fetch_optional(&mut *tx)
        .await
        .map_err(storage("look up user"))?;

        // A locked account gets the same answer as a wrong password or an
        // unknown email, after the same hash work, so the response never says
        // that the account exists or is locked. The lock is in the log and the
        // audit trail.
        if let Some(row) = &found {
            let locked_until: Option<DateTime<Utc>> = row.get("locked_until");
            if locked_until.is_some_and(|until| until > Utc::now()) {
                let id: Uuid = row.get("id");
                let (password, hash) = (input.password, self.dummy_hash.as_ref().clone());
                let _ =
                    tokio::task::spawn_blocking(move || crypto::verify_password(&password, &hash))
                        .await
                        .map_err(storage("verify password"))?;
                self.db.audit(&mut tx, Some(id), "login_refused_locked", Some(id), None).await?;
                tx.commit().await.map_err(storage("record refused sign-in"))?;
                tracing::warn!(
                    event = "login_rate_limited",
                    user_id = %id,
                    request_id = %transport::request_id(),
                    "sign-in refused: account is temporarily locked"
                );
                return Err(AppError::Unauthorized(INVALID_LOGIN.into()));
            }
        }

        // Always run a hash verification so response time does not reveal
        // whether the email exists.
        let hash = found.as_ref().map_or_else(
            || self.dummy_hash.as_ref().clone(),
            |row| row.get::<String, _>("password_hash"),
        );
        let password = input.password;
        let mut ok = tokio::task::spawn_blocking(move || crypto::verify_password(&password, &hash))
            .await
            .map_err(storage("verify password"))?;

        // A disabled account is refused with the same answer as a wrong
        // password, after the same work, so the response does not say which
        // accounts exist or are disabled. The reason is in the log and the
        // audit trail.
        let disabled = found
            .as_ref()
            .is_some_and(|row| row.get::<Option<DateTime<Utc>>, _>("disabled_at").is_some());
        if ok && disabled {
            let id: Uuid = found.as_ref().expect("a disabled account was found").get("id");
            self.db.audit(&mut tx, Some(id), "login_refused_disabled", Some(id), None).await?;
            tx.commit().await.map_err(storage("record refused sign-in"))?;
            tracing::warn!(
                event = "login_refused_disabled",
                user_id = %id,
                request_id = %transport::request_id(),
                "sign-in refused: the account is disabled"
            );
            return Err(AppError::Unauthorized(INVALID_LOGIN.into()));
        }

        let disclosures = Disclosures::new();
        let mut mfa_enabled = false;
        if let (true, Some(row)) = (ok, &found) {
            let id: Uuid = row.get("id");
            if let Some(ciphertext) = row.get::<Option<String>, _>("mfa_secret") {
                mfa_enabled = true;
                let secret = self
                    .db
                    .reveal(
                        &self.db.members.mfa_secret,
                        id,
                        ciphertext,
                        id,
                        "verify-sign-in-code",
                        &disclosures,
                    )
                    .await?;
                let code = input.totp.into_option().unwrap_or_default();
                ok = totp::verify(&secret, &code, unix_now());
            }
        }

        let Some(row) = found.filter(|_| ok) else {
            // Unknown email: nothing to count. Known email: count and maybe lock.
            let user_id: Option<Uuid> = sqlx::query_scalar(
                "UPDATE users SET failed_logins = failed_logins + 1,
                        locked_until = CASE WHEN failed_logins + 1 >= $2
                            THEN now() + make_interval(mins => $3) ELSE locked_until END
                 WHERE email = $1 RETURNING id",
            )
            .bind(&email)
            .bind(MAX_FAILED_LOGINS)
            .bind(LOCKOUT_MINUTES)
            .fetch_optional(&mut *tx)
            .await
            .map_err(storage("record failed sign-in"))?;
            if user_id.is_some() {
                self.db.audit(&mut tx, user_id, "login_failed", user_id, None).await?;
            }
            drop(disclosures);
            tx.commit().await.map_err(storage("record failed sign-in"))?;
            tracing::warn!(
                event = "login_failed",
                user_id = %user_id.map_or_else(|| "unknown".to_owned(), |id| id.to_string()),
                request_id = %transport::request_id(),
                "failed sign-in"
            );
            return Err(AppError::Unauthorized(INVALID_LOGIN.into()));
        };

        let user_id: Uuid = row.get("id");
        sqlx::query(
            "UPDATE users SET failed_logins = 0, locked_until = NULL, last_login_at = now() WHERE id = $1",
        )
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(storage("reset failed sign-ins"))?;
        sqlx::query("DELETE FROM sessions WHERE expires_at < now()")
            .execute(&mut *tx)
            .await
            .map_err(storage("remove expired sessions"))?;
        let token = crypto::new_session_token();
        sqlx::query(
            "INSERT INTO sessions (token_hash, user_id, expires_at, tenant_id)
             VALUES ($1, $2, now() + make_interval(hours => $3), $4)",
        )
        .bind(crypto::sha256_hex(&token))
        .bind(user_id)
        .bind(self.settings.session_hours)
        .bind(self.db.tenant().to_string())
        .execute(&mut *tx)
        .await
        .map_err(storage("create session"))?;
        self.db.audit(&mut tx, Some(user_id), "login", None, None).await?;
        disclosures.persist(&mut tx, self.db.tenant(), user_id).await?;
        tx.commit().await.map_err(storage("create session"))?;

        transport::set_user(user_id);
        transport::set_cookie(self.cookie(&token, i64::from(self.settings.session_hours) * 3600));
        tracing::info!(event = "login", user_id = %user_id, request_id = %transport::request_id(), "signed in");
        Ok(SessionUser {
            id: user_id.to_string(),
            email,
            full_name: row.get("full_name"),
            role: row.get("role"),
            mfa_enabled,
        })
    }

    pub async fn logout(&self, user: &CurrentUser) -> Result<OkBody> {
        let mut tx = self.db.tx().await?;
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(&user.session_hash)
            .execute(&mut *tx)
            .await
            .map_err(storage("end session"))?;
        self.db.audit(&mut tx, Some(user.id), "logout", None, None).await?;
        tx.commit().await.map_err(storage("end session"))?;
        transport::set_cookie(self.cookie("", 0));
        Ok(OkBody { ok: true })
    }

    /// Changes the caller's own password. Every session of the user ends,
    /// this one included, and the caller gets a fresh one: a session opened
    /// with the old password, anywhere, stops working at once.
    pub async fn change_password(
        &self,
        user: &CurrentUser,
        body: ChangePassword,
    ) -> Result<OkBody> {
        if body.new_password.chars().count() < MIN_PASSWORD_LEN || body.new_password.len() > 1024 {
            return Err(bad(format!("Password must be at least {MIN_PASSWORD_LEN} characters")));
        }
        if body.new_password == body.current_password {
            return Err(bad("The new password must be different from the current one"));
        }
        let mut tx = self.db.tx().await?;
        let stored: String =
            sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1 FOR UPDATE")
                .bind(user.id)
                .fetch_one(&mut *tx)
                .await
                .map_err(storage("load user"))?;
        let (current, new) = (body.current_password, body.new_password);
        let (matches, new_hash) = tokio::task::spawn_blocking(move || {
            (crypto::verify_password(&current, &stored), crypto::hash_password(&new))
        })
        .await
        .map_err(storage("verify password"))?;
        if !matches {
            self.db
                .audit(&mut tx, Some(user.id), "password_change_refused", Some(user.id), None)
                .await?;
            tx.commit().await.map_err(storage("record refused password change"))?;
            tracing::warn!(
                event = "password_change_refused",
                user_id = %user.id,
                request_id = %transport::request_id(),
                "password change refused: the current password was wrong"
            );
            return Err(bad("The current password is not correct"));
        }
        let new_hash = new_hash.map_err(storage("hash password"))?;
        sqlx::query(
            "UPDATE users SET password_hash = $2, password_changed_at = now(), failed_logins = 0,
                    locked_until = NULL
             WHERE id = $1",
        )
        .bind(user.id)
        .bind(new_hash)
        .execute(&mut *tx)
        .await
        .map_err(storage("change password"))?;
        let ended = sqlx::query("DELETE FROM sessions WHERE user_id = $1")
            .bind(user.id)
            .execute(&mut *tx)
            .await
            .map_err(storage("end sessions"))?
            .rows_affected();
        let token = crypto::new_session_token();
        sqlx::query(
            "INSERT INTO sessions (token_hash, user_id, expires_at, tenant_id)
             VALUES ($1, $2, now() + make_interval(hours => $3), $4)",
        )
        .bind(crypto::sha256_hex(&token))
        .bind(user.id)
        .bind(self.settings.session_hours)
        .bind(self.db.tenant().to_string())
        .execute(&mut *tx)
        .await
        .map_err(storage("create session"))?;
        self.db.audit(&mut tx, Some(user.id), "password_changed", Some(user.id), None).await?;
        tx.commit().await.map_err(storage("change password"))?;
        transport::set_cookie(self.cookie(&token, i64::from(self.settings.session_hours) * 3600));
        tracing::info!(
            event = "password_changed",
            user_id = %user.id,
            sessions_ended = ended,
            request_id = %transport::request_id(),
            "password changed; every earlier session ended"
        );
        Ok(OkBody { ok: true })
    }

    /// Everything held about the signed-in user, in one JSON document: the
    /// account, open sessions, the applications they created or decided (id
    /// and reference), and their own audit entries, newest first, at most
    /// `MAX_EXPORTED_ACTIVITY`. The export itself is audited. Each part is
    /// read with a bound, so the response stays small whatever the history.
    pub async fn export_own_data(&self, user: &CurrentUser) -> Result<AccountExport> {
        let tenant = self.db.tenant().to_string();
        let mut tx = self.db.tx().await?;
        let account = sqlx::query(
            "SELECT u.email, u.full_name, u.role, u.created_at, u.last_login_at,
                    u.password_changed_at, m.confirmed_at IS NOT NULL AS mfa_enabled
               FROM users u LEFT JOIN user_mfa m ON m.user_id = u.id AND m.tenant_id = $1
              WHERE u.tenant_id = $1 AND u.id = $2",
        )
        .bind(&tenant)
        .bind(user.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(storage("export account"))?
        .ok_or(AppError::NotFound)?;
        let open_sessions: Vec<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT expires_at FROM sessions
              WHERE tenant_id = $1 AND user_id = $2 AND expires_at > now()
              ORDER BY expires_at DESC LIMIT 100",
        )
        .bind(&tenant)
        .bind(user.id)
        .fetch_all(&mut *tx)
        .await
        .map_err(storage("export sessions"))?;
        let applications = sqlx::query(
            "SELECT id, reference, CASE WHEN created_by = $2 THEN 'created' ELSE 'decided' END AS relation
               FROM applications
              WHERE tenant_id = $1 AND (created_by = $2 OR decided_by = $2)
              ORDER BY created_at DESC, id DESC LIMIT $3",
        )
        .bind(&tenant)
        .bind(user.id)
        .bind(MAX_EXPORTED_APPLICATIONS)
        .fetch_all(&mut *tx)
        .await
        .map_err(storage("export applications"))?;
        let mut activity: Vec<AuditEntry> = sqlx::query(
            "SELECT id, at, user_id, action, entity_id, detail, request_id FROM audit_log
              WHERE tenant_id = $1 AND user_id = $2 ORDER BY id DESC LIMIT $3",
        )
        .bind(&tenant)
        .bind(user.id)
        .bind(MAX_EXPORTED_ACTIVITY + 1)
        .fetch_all(&mut *tx)
        .await
        .map_err(storage("export activity"))?
        .iter()
        .map(|row| AuditEntry {
            id: row.get("id"),
            at: super::applications::wire_time(row.get("at")),
            user_id: row.get::<Option<Uuid>, _>("user_id").map(|id| id.to_string()),
            action: row.get("action"),
            entity_id: row.get::<Option<Uuid>, _>("entity_id").map(|id| id.to_string()),
            detail: row.get("detail"),
            request_id: row.get("request_id"),
        })
        .collect();
        let activity_truncated =
            activity.len() > usize::try_from(MAX_EXPORTED_ACTIVITY).unwrap_or(usize::MAX);
        activity.truncate(usize::try_from(MAX_EXPORTED_ACTIVITY).unwrap_or(usize::MAX));
        self.db.audit(&mut tx, Some(user.id), "account_exported", Some(user.id), None).await?;
        tx.commit().await.map_err(storage("export account"))?;
        tracing::info!(
            event = "account_exported",
            user_id = %user.id,
            request_id = %transport::request_id(),
            "a user exported their own data"
        );
        Ok(AccountExport {
            exported_at: super::applications::wire_time(Utc::now()),
            account: AccountRecord {
                id: user.id.to_string(),
                email: account.get("email"),
                full_name: account.get("full_name"),
                role: account.get("role"),
                mfa_enabled: account.get("mfa_enabled"),
                created_at: super::applications::wire_time(account.get("created_at")),
                last_login_at: account
                    .get::<Option<DateTime<Utc>>, _>("last_login_at")
                    .map(super::applications::wire_time),
                password_changed_at: account
                    .get::<Option<DateTime<Utc>>, _>("password_changed_at")
                    .map(super::applications::wire_time),
            },
            open_sessions: open_sessions.into_iter().map(super::applications::wire_time).collect(),
            applications: applications
                .iter()
                .map(|row| ApplicationLink {
                    id: row.get::<Uuid, _>("id").to_string(),
                    reference: row.get("reference"),
                    relation: row.get("relation"),
                })
                .collect(),
            activity,
            activity_truncated,
        })
    }

    pub async fn mfa_enrol(&self, user: &CurrentUser) -> Result<MfaEnrolment> {
        if user.mfa_enabled {
            return Err(AppError::Conflict("Two-factor sign-in is already on".into()));
        }
        let mut bytes = [0u8; 20];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let secret = totp::base32_encode(&bytes);
        let sealed = self.db.seal(&self.db.members.mfa_secret, user.id, &secret)?;
        let mut tx = self.db.tx().await?;
        sqlx::query(
            "INSERT INTO user_mfa (user_id, secret_ciphertext, tenant_id) VALUES ($1, $2, $3)
             ON CONFLICT (user_id) DO UPDATE SET secret_ciphertext = EXCLUDED.secret_ciphertext
             WHERE user_mfa.confirmed_at IS NULL AND user_mfa.tenant_id = $3",
        )
        .bind(user.id)
        .bind(sealed.ciphertext())
        .bind(self.db.tenant().to_string())
        .execute(&mut *tx)
        .await
        .map_err(storage("store two-factor secret"))?;
        self.db.audit(&mut tx, Some(user.id), "mfa_enrolment_started", Some(user.id), None).await?;
        tx.commit().await.map_err(storage("store two-factor secret"))?;
        let account = user.email.replace(['?', '&', ' '], "");
        Ok(MfaEnrolment {
            otpauth_url: format!(
                "otpauth://totp/LoanDesk:{account}?secret={secret}&issuer=LoanDesk"
            ),
            secret,
        })
    }

    pub async fn mfa_confirm(&self, user: &CurrentUser, code: &str) -> Result<OkBody> {
        let mut tx = self.db.tx().await?;
        let ciphertext: Option<String> = sqlx::query_scalar(
            "SELECT secret_ciphertext FROM user_mfa WHERE user_id = $1 AND confirmed_at IS NULL FOR UPDATE",
        )
        .bind(user.id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(storage("load two-factor secret"))?;
        let ciphertext = ciphertext.ok_or_else(|| bad("Start two-factor set-up first"))?;
        let disclosures = Disclosures::new();
        let secret = self
            .db
            .reveal(
                &self.db.members.mfa_secret,
                user.id,
                ciphertext,
                user.id,
                "confirm-enrolment",
                &disclosures,
            )
            .await?;
        if !totp::verify(&secret, code, unix_now()) {
            drop(disclosures);
            return Err(bad("That code is not valid. Check the authenticator app and try again."));
        }
        sqlx::query("UPDATE user_mfa SET confirmed_at = now() WHERE user_id = $1")
            .bind(user.id)
            .execute(&mut *tx)
            .await
            .map_err(storage("confirm two-factor"))?;
        // Other sessions were opened without the second factor: end them.
        sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash <> $2")
            .bind(user.id)
            .bind(&user.session_hash)
            .execute(&mut *tx)
            .await
            .map_err(storage("end other sessions"))?;
        self.db.audit(&mut tx, Some(user.id), "mfa_enabled", Some(user.id), None).await?;
        disclosures.persist(&mut tx, self.db.tenant(), user.id).await?;
        tx.commit().await.map_err(storage("confirm two-factor"))?;
        Ok(OkBody { ok: true })
    }
}

#[cfg(test)]
mod tests {
    use super::session_cookie;

    #[test]
    fn session_cookies_are_http_only_secure_and_same_site() {
        let cookie = session_cookie("token", 28_800, true);
        let attributes: Vec<&str> = cookie.split("; ").collect();
        assert_eq!(attributes[0], "loandesk_session=token");
        for required in ["HttpOnly", "SameSite=Strict", "Secure", "Path=/", "Max-Age=28800"] {
            assert!(attributes.contains(&required), "{cookie} lacks {required}");
        }
        // Signing out clears it with the same attributes.
        let cleared = session_cookie("", 0, true);
        assert!(cleared.contains("HttpOnly") && cleared.contains("SameSite=Strict"));
        assert!(cleared.contains("Max-Age=0") && cleared.contains("Secure"));
        // Only a local plain-HTTP stack leaves out Secure (production refuses
        // COOKIE_SECURE=false; see config.rs).
        assert!(!session_cookie("token", 1, false).contains("Secure"));
    }
}
