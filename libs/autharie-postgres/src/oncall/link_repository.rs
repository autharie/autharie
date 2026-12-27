use chrono::{DateTime, Duration, Utc};
use std::str::FromStr;

use autharie_domain::{
    CoreError,
    oncall::links::{ChatLinkRepository, ChatSystem, ChatUserId, LinkCodeHash, OperatorSubject},
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;

const CODE_RETENTION_DAYS: i64 = 1;

fn failed(what: &str, e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: format!("Failed to {what}: {e}"),
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = ChatLink, backend = Postgres)]
pub struct PostgresChatLinkRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresChatLinkRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }
}

#[cfg_attr(coverage_nightly, coverage(off))]
#[traced_queries]
impl ChatLinkRepository for PostgresChatLinkRepository<'_> {
    async fn create_code(
        &self,
        system: ChatSystem,
        chat_user: &ChatUserId,
        code_hash: LinkCodeHash,
        expires_at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            "DELETE FROM oncall_link_codes WHERE expires_at < $1",
            expires_at - Duration::days(CODE_RETENTION_DAYS),
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("purge old link codes", e))?;

        sqlx::query!(
            r#"
            INSERT INTO oncall_link_codes (code_hash, system, chat_user_id, expires_at)
            VALUES ($1, $2, $3, $4)
            "#,
            code_hash.as_bytes(),
            system.as_str(),
            chat_user.as_str(),
            expires_at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("store a link code", e))?;

        Ok(())
    }

    async fn consume_code(
        &self,
        code_hash: LinkCodeHash,
        now: DateTime<Utc>,
    ) -> Result<Option<(ChatSystem, ChatUserId)>, CoreError> {
        let mut tx = self.tx.lock().await;

        let row = sqlx::query!(
            r#"
            UPDATE oncall_link_codes
            SET used_at = $2
            WHERE code_hash = $1 AND used_at IS NULL AND expires_at > $2
            RETURNING system, chat_user_id
            "#,
            code_hash.as_bytes(),
            now,
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("consume a link code", e))?;

        row.map(|row| {
            Ok((
                ChatSystem::from_str(row.system.as_str())?,
                ChatUserId::from_str(row.chat_user_id.as_str())?,
            ))
        })
        .transpose()
    }

    async fn link(
        &self,
        system: ChatSystem,
        chat_user: &ChatUserId,
        subject: &OperatorSubject,
        at: DateTime<Utc>,
    ) -> Result<(), CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            r#"
            DELETE FROM oncall_chat_links
            WHERE system = $1 AND (chat_user_id = $2 OR subject = $3)
            "#,
            system.as_str(),
            chat_user.as_str(),
            subject.as_str(),
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("replace a chat link", e))?;

        sqlx::query!(
            r#"
            INSERT INTO oncall_chat_links (system, chat_user_id, subject, linked_at)
            VALUES ($1, $2, $3, $4)
            "#,
            system.as_str(),
            chat_user.as_str(),
            subject.as_str(),
            at,
        )
        .execute(&mut ***tx)
        .await
        .map_err(|e| failed("store a chat link", e))?;

        Ok(())
    }

    async fn subject_of(
        &self,
        system: ChatSystem,
        chat_user: &ChatUserId,
    ) -> Result<Option<OperatorSubject>, CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query_scalar!(
            "SELECT subject FROM oncall_chat_links WHERE system = $1 AND chat_user_id = $2",
            system.as_str(),
            chat_user.as_str(),
        )
        .fetch_optional(&mut ***tx)
        .await
        .map_err(|e| failed("read a chat link", e))?
        .map(|subject| OperatorSubject::from_str(subject.as_str()))
        .transpose()
    }

    async fn unlink(&self, system: ChatSystem, chat_user: &ChatUserId) -> Result<bool, CoreError> {
        let mut tx = self.tx.lock().await;

        sqlx::query!(
            "DELETE FROM oncall_chat_links WHERE system = $1 AND chat_user_id = $2",
            system.as_str(),
            chat_user.as_str(),
        )
        .execute(&mut ***tx)
        .await
        .map(|done| done.rows_affected() > 0)
        .map_err(|e| failed("remove a chat link", e))
    }
}
