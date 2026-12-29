use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rim_core::conversation::model::ConversationId;
use rim_core::conversation_read_state::repository::{
    ConversationReadStateRepository, ConversationUnread,
};
use rim_core::repository::error::RepoResult;
use rim_core::user::model::UserId;
use sea_orm::prelude::Uuid;
use sea_orm::{ConnectionTrait, DbBackend, Statement};

use crate::DbHandle;
use crate::error::map_db_err;
use crate::sea_orm_impl::relay::hidden;

pub struct SeaOrmConversationReadStateRepository {
    pub db: DbHandle,
}

impl SeaOrmConversationReadStateRepository {
    pub fn new(db: DbHandle) -> Self {
        Self { db }
    }
}

#[async_trait]
impl ConversationReadStateRepository for SeaOrmConversationReadStateRepository {
    async fn upsert(
        &self,
        user_id: UserId,
        conversation_id: ConversationId,
        last_read_at: DateTime<Utc>,
    ) -> RepoResult<()> {
        let user_uuid: Uuid = user_id.into();
        let conv_uuid: Uuid = conversation_id.into();
        let ts: chrono::DateTime<chrono::FixedOffset> = last_read_at.into();

        // UPSERT with forward-only guard: never move last_read_at backwards.
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                r#"INSERT INTO conversation_read_state (user_id, conversation_id, last_read_at)
                   VALUES ($1, $2, $3)
                   ON CONFLICT (user_id, conversation_id)
                   DO UPDATE SET last_read_at = EXCLUDED.last_read_at
                   WHERE conversation_read_state.last_read_at < EXCLUDED.last_read_at"#,
                [user_uuid.into(), conv_uuid.into(), ts.into()],
            ))
            .await
            .map_err(map_db_err)?;

        Ok(())
    }

    async fn get_unread_counts(
        &self,
        user_id: UserId,
        conversation_ids: &[ConversationId],
    ) -> RepoResult<Vec<ConversationUnread>> {
        if conversation_ids.is_empty() {
            return Ok(vec![]);
        }

        let user_uuid: Uuid = user_id.into();
        let conv_uuids: Vec<Uuid> = conversation_ids.iter().copied().map(Into::into).collect();

        // Baseline: the last read, else when the user joined (conversation_member.joined_at),
        // else conversation.created_at for a conversation without a member row (callers pass
        // joined conversations only, so that fallback is defensive). A
        // conversation hidden by the request inbox has no count.
        let rows = self
            .db
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                format!(
                    r#"SELECT c.id AS conversation_id, COUNT(m.id) AS unread_count,
                       COALESCE(crs.last_read_at, cm.joined_at, c.created_at) AS unread_after
                   FROM conversation c
                   LEFT JOIN conversation_member cm
                       ON cm.user_id = $1 AND cm.conversation_id = c.id
                   LEFT JOIN conversation_read_state crs
                       ON crs.user_id = $1 AND crs.conversation_id = c.id
                   LEFT JOIN message m
                       ON m.conversation_id = c.id
                       AND m.sent_at > COALESCE(crs.last_read_at, cm.joined_at, c.created_at)
                       AND m.thread_id IS NULL
                       AND m.is_deleted = false
                       AND m.sent_by != $1
                   WHERE c.id = ANY($2) AND NOT {}
                   GROUP BY c.id, COALESCE(crs.last_read_at, cm.joined_at, c.created_at)
                   HAVING COUNT(m.id) > 0"#,
                    hidden("$1", "c.id")
                ),
                [user_uuid.into(), conv_uuids.into()],
            ))
            .await
            .map_err(map_db_err)?;

        let mut result = Vec::with_capacity(rows.len());
        for row in rows {
            let conv_id: Uuid = row.try_get("", "conversation_id").map_err(map_db_err)?;
            let count: i64 = row.try_get("", "unread_count").map_err(map_db_err)?;
            let unread_after: DateTime<Utc> =
                row.try_get("", "unread_after").map_err(map_db_err)?;
            result.push(ConversationUnread {
                conversation_id: conv_id.into(),
                count,
                unread_after,
            });
        }

        Ok(result)
    }

    async fn mark_all_read(
        &self,
        user_id: UserId,
        conversation_ids: &[ConversationId],
        read_at: DateTime<Utc>,
    ) -> RepoResult<()> {
        if conversation_ids.is_empty() {
            return Ok(());
        }

        let user_uuid: Uuid = user_id.into();
        let conv_uuids: Vec<Uuid> = conversation_ids.iter().copied().map(Into::into).collect();
        let ts: chrono::DateTime<chrono::FixedOffset> = read_at.into();

        // Bulk UPSERT with forward-only guard.
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                r#"INSERT INTO conversation_read_state (user_id, conversation_id, last_read_at)
                   SELECT $1, unnest($2::uuid[]), $3
                   ON CONFLICT (user_id, conversation_id)
                   DO UPDATE SET last_read_at = EXCLUDED.last_read_at
                   WHERE conversation_read_state.last_read_at < EXCLUDED.last_read_at"#,
                [user_uuid.into(), conv_uuids.into(), ts.into()],
            ))
            .await
            .map_err(map_db_err)?;

        Ok(())
    }

    async fn rewind(
        &self,
        user_id: UserId,
        conversation_id: ConversationId,
        to: DateTime<Utc>,
    ) -> RepoResult<bool> {
        let user_uuid: Uuid = user_id.into();
        let conv_uuid: Uuid = conversation_id.into();
        let ts: chrono::DateTime<chrono::FixedOffset> = to.into();

        // The only path that moves the marker backward: the guard is the reverse of `upsert`'s.
        // The SELECT lets an existing marker reach that guard. Without one it yields a row only
        // for a time before the unread count's baseline, so no unread message stops counting.
        let result = self
            .db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                r#"INSERT INTO conversation_read_state (user_id, conversation_id, last_read_at)
                   SELECT $1::uuid, c.id, $3::timestamptz
                   FROM conversation c
                   LEFT JOIN conversation_member cm
                       ON cm.user_id = $1::uuid AND cm.conversation_id = c.id
                   WHERE c.id = $2::uuid
                     AND ($3::timestamptz < COALESCE(cm.joined_at, c.created_at)
                          OR EXISTS (SELECT 1 FROM conversation_read_state crs
                                     WHERE crs.user_id = $1::uuid
                                       AND crs.conversation_id = $2::uuid))
                   ON CONFLICT (user_id, conversation_id)
                   DO UPDATE SET last_read_at = EXCLUDED.last_read_at
                   WHERE conversation_read_state.last_read_at > EXCLUDED.last_read_at"#,
                [user_uuid.into(), conv_uuid.into(), ts.into()],
            ))
            .await
            .map_err(map_db_err)?;

        Ok(result.rows_affected() > 0)
    }

    async fn advance_receipt(
        &self,
        user_id: UserId,
        conversation_id: ConversationId,
        up_to: DateTime<Utc>,
    ) -> RepoResult<Option<DateTime<Utc>>> {
        let user_uuid: Uuid = user_id.into();
        let conv_uuid: Uuid = conversation_id.into();
        let ts: chrono::DateTime<chrono::FixedOffset> = up_to.into();

        // One statement, so concurrent receipts of one person never move it backward.
        self.db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                r#"INSERT INTO direct_read_receipt (user_id, conversation_id, read_up_to)
                   SELECT $1::uuid, $2::uuid, m.sent_at
                   FROM message m
                   WHERE m.conversation_id = $2::uuid
                     AND m.thread_id IS NULL
                     AND m.sent_by <> $1::uuid
                     AND m.sent_at <= $3::timestamptz
                   ORDER BY m.sent_at DESC
                   LIMIT 1
                   ON CONFLICT (user_id, conversation_id)
                   DO UPDATE SET read_up_to = EXCLUDED.read_up_to
                   WHERE direct_read_receipt.read_up_to < EXCLUDED.read_up_to
                   RETURNING read_up_to"#,
                [user_uuid.into(), conv_uuid.into(), ts.into()],
            ))
            .await
            .map_err(map_db_err)?
            .map(|row| row.try_get("", "read_up_to").map_err(map_db_err))
            .transpose()
    }

    async fn receipts(
        &self,
        conversation_id: ConversationId,
    ) -> RepoResult<Vec<(UserId, DateTime<Utc>)>> {
        let conv_uuid: Uuid = conversation_id.into();
        self.db
            .query_all_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT user_id, read_up_to FROM direct_read_receipt WHERE conversation_id = $1",
                [conv_uuid.into()],
            ))
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(|row| {
                let user_id: Uuid = row.try_get("", "user_id").map_err(map_db_err)?;
                let read_up_to: DateTime<Utc> =
                    row.try_get("", "read_up_to").map_err(map_db_err)?;
                Ok((user_id.into(), read_up_to))
            })
            .collect()
    }
}
