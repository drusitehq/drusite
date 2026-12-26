// SPDX-License-Identifier: AGPL-3.0-or-later

//! Accounts, as sign-in sees them.

use drusite_model::UserId;
use uuid::Uuid;

use super::error::{AuthError, AuthResult};
use crate::app::AppState;

#[derive(Debug, Clone)]
pub(super) struct Account {
    pub id: UserId,
    pub email: String,
    pub email_verified: bool,
    pub display_name: String,
    pub disabled: bool,
    /// Which run of sign-ins this is: see [`hold`].
    pub epoch: i64,
}

type Row = (Uuid, String, bool, String, bool, i64);

fn from_row((id, email, email_verified, display_name, disabled, epoch): Row) -> Account {
    Account {
        id: UserId::from_uuid(id),
        email,
        email_verified,
        display_name,
        disabled,
        epoch,
    }
}

const COLUMNS: &str =
    "id, email, email_verified, display_name, disabled_at IS NOT NULL, sign_in_epoch";

/// Keeps the account as it is until the caller's transaction ends, for adding a way in to it: a
/// session, a code, a password. Refuses if it was disabled, or if its sign-ins were all ended
/// (`epoch` moved on) since the caller checked who this is.
pub(super) async fn hold(
    conn: &mut sqlx::PgConnection,
    user: UserId,
    epoch: i64,
) -> AuthResult<()> {
    let held: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM users
         WHERE id = $1 AND sign_in_epoch = $2 AND disabled_at IS NULL FOR SHARE",
    )
    .bind(user.as_uuid())
    .bind(epoch)
    .fetch_optional(&mut *conn)
    .await?;
    held.map(|_| ()).ok_or(AuthError::Unauthorized(
        "signed_out",
        "this account was signed out meanwhile; sign in again",
    ))
}

pub(super) async fn by_email(state: &AppState, email: &str) -> AuthResult<Option<Account>> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users WHERE lower(email) = lower($1)"
    )))
    .bind(email)
    .fetch_optional(state.db().pool())
    .await?;
    Ok(row.map(from_row))
}

pub(super) async fn by_id(state: &AppState, id: UserId) -> AuthResult<Option<Account>> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users WHERE id = $1"
    )))
    .bind(id.as_uuid())
    .fetch_optional(state.db().pool())
    .await?;
    Ok(row.map(from_row))
}

/// A plausible email address: something@something, no spaces, a sane length. Whether it's
/// real is for the mail server to say.
pub(super) fn normalize_email(email: &str) -> AuthResult<String> {
    let email = email.trim();
    let ok = email.len() <= 254
        && !email.chars().any(char::is_whitespace)
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
        });
    if ok {
        Ok(email.to_owned())
    } else {
        Err(AuthError::bad(
            "bad_email",
            "that doesn't look like an email address",
        ))
    }
}

/// Makes an account. Fails with `account_exists` if the email is taken.
pub(super) async fn create(
    state: &AppState,
    email: &str,
    display_name: &str,
    email_verified: bool,
) -> AuthResult<Account> {
    let mut tx = state.db().pool().begin().await?;
    let account = create_in(&mut tx, UserId::new(), email, display_name, email_verified).await?;
    tx.commit().await?;
    Ok(account)
}

/// Makes an account with a chosen ID (a passkey sign-up registers the passkey for the ID before
/// the account exists), inside the caller's transaction. Whatever first signs in to the account
/// goes in the same one: added later, it could land on an account someone else has proven theirs.
pub(super) async fn create_in(
    conn: &mut sqlx::PgConnection,
    id: UserId,
    email: &str,
    display_name: &str,
    email_verified: bool,
) -> AuthResult<Account> {
    let result = sqlx::query(
        "INSERT INTO users (id, email, email_verified, display_name) VALUES ($1, $2, $3, $4)",
    )
    .bind(id.as_uuid())
    .bind(email)
    .bind(email_verified)
    .bind(display_name.trim())
    .execute(&mut *conn)
    .await;
    match result {
        Ok(_) => Ok(Account {
            id,
            email: email.to_owned(),
            email_verified,
            display_name: display_name.trim().to_owned(),
            disabled: false,
            epoch: 0,
        }),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Err(AuthError::bad(
            "account_exists",
            "an account with that email already exists; sign in instead",
        )),
        Err(e) => Err(e.into()),
    }
}

/// Someone proved they receive mail at the account's address. Returns the account's epoch.
///
/// The first time, whoever made the account hadn't: anyone can sign up with any address. So
/// every way in that was set up before goes, and so do the AI providers, which would be sent the
/// new owner's notes. `same_person` keeps it all: the proof came from a browser already signed in
/// to the account.
pub(super) async fn prove_email(
    state: &AppState,
    user: UserId,
    same_person: bool,
) -> AuthResult<i64> {
    let mut tx = state.db().as_system().await?;
    let row: Option<(bool, i64)> = sqlx::query_as(
        "SELECT email_verified, sign_in_epoch FROM users WHERE id = $1 FOR NO KEY UPDATE",
    )
    .bind(user.as_uuid())
    .fetch_optional(&mut *tx)
    .await?;
    let (verified, epoch) = row.ok_or(AuthError::NotFound)?;
    if verified {
        return Ok(epoch);
    }
    sqlx::query("UPDATE users SET email_verified = true WHERE id = $1")
        .bind(user.as_uuid())
        .execute(&mut *tx)
        .await?;
    if same_person {
        tx.commit().await?;
        return Ok(epoch);
    }
    for sql in [
        "DELETE FROM password_credentials WHERE user_id = $1",
        "DELETE FROM totp_credentials WHERE user_id = $1",
        "DELETE FROM passkeys WHERE user_id = $1",
        "DELETE FROM oidc_identities WHERE user_id = $1",
        "DELETE FROM recovery_tokens WHERE user_id = $1 AND used_at IS NULL",
        "DELETE FROM ai_choices WHERE user_id = $1",
        "DELETE FROM ai_providers WHERE user_id = $1",
    ] {
        sqlx::query(sql)
            .bind(user.as_uuid())
            .execute(&mut *tx)
            .await?;
    }
    let ended = super::tokens::end_all(&mut tx, user, "email proven by its owner").await?;
    tx.commit().await?;
    tracing::info!(%user, "email proven: what was set up before is gone");
    let epoch = ended.epoch;
    ended.announce(state, user).await;
    Ok(epoch)
}

/// Rate limits, kept in Postgres so every server node counts together.
pub(super) mod limits {
    use super::{AuthError, AuthResult};
    use crate::app::AppState;

    /// Counts one more try at `key`, or refuses if there were `max` in the last `minutes`.
    /// Counted before the try is checked and one at a time per key, so tries sent together can't
    /// all go by the same count. [`clear`] it when the try turns out right.
    pub(crate) async fn reserve(
        state: &AppState,
        key: &str,
        max: i64,
        minutes: i32,
    ) -> AuthResult<()> {
        let mut tx = state.db().pool().begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('auth_attempts:' || $1, 0))")
            .bind(key)
            .execute(&mut *tx)
            .await?;
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM auth_attempts
             WHERE key = $1 AND at > now() - make_interval(mins => $2)",
        )
        .bind(key)
        .bind(minutes)
        .fetch_one(&mut *tx)
        .await?;
        if count >= max {
            return Err(AuthError::TooManyAttempts);
        }
        // The time now, not the transaction's: it may have waited its turn.
        sqlx::query("INSERT INTO auth_attempts (key, at) VALUES ($1, clock_timestamp())")
            .bind(key)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn clear(state: &AppState, key: &str) -> AuthResult<()> {
        sqlx::query("DELETE FROM auth_attempts WHERE key = $1")
            .bind(key)
            .execute(state.db().pool())
            .await?;
        Ok(())
    }
}
