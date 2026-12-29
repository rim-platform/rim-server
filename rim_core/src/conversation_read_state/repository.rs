use async_trait::async_trait;
use chrono::{DateTime, Utc};
#[cfg(any(test, feature = "mocks"))]
use mockall::automock;

use crate::conversation::model::ConversationId;
use crate::repository::error::RepoResult;
use crate::user::model::UserId;

/// One conversation's unread messages for a user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationUnread {
    pub conversation_id: ConversationId,
    pub count: i64,
    /// Messages sent after this time count as unread.
    pub unread_after: DateTime<Utc>,
}

#[async_trait]
#[cfg_attr(any(test, feature = "mocks"), automock)]
pub trait ConversationReadStateRepository: Send + Sync {
    async fn upsert(
        &self,
        user_id: UserId,
        conversation_id: ConversationId,
        last_read_at: DateTime<Utc>,
    ) -> RepoResult<()>;

    async fn get_unread_counts(
        &self,
        user_id: UserId,
        conversation_ids: &[ConversationId],
    ) -> RepoResult<Vec<ConversationUnread>>;

    async fn mark_all_read(
        &self,
        user_id: UserId,
        conversation_ids: &[ConversationId],
        read_at: DateTime<Utc>,
    ) -> RepoResult<()>;

    /// Moves the read marker back to `to`, the only path that moves it backward. Nothing becomes
    /// less unread: a marker already at or before `to` stays where it is, and without a marker one
    /// is written only when `to` is before the baseline the unread count starts from (when the
    /// user joined, else when the conversation was created).
    ///
    /// Returns whether the marker was written.
    ///
    /// # Errors
    /// Storage errors.
    async fn rewind(
        &self,
        user_id: UserId,
        conversation_id: ConversationId,
        to: DateTime<Utc>,
    ) -> RepoResult<bool>;

    /// Moves the user's receipt forward to the newest top-level message by someone else sent at or
    /// before `up_to`. The read marker stays as it is.
    ///
    /// Returns the receipt's new time; `None` when there is no such message, or the receipt is
    /// already there or later.
    ///
    /// # Errors
    /// Storage errors.
    async fn advance_receipt(
        &self,
        user_id: UserId,
        conversation_id: ConversationId,
        up_to: DateTime<Utc>,
    ) -> RepoResult<Option<DateTime<Utc>>>;

    /// The receipts of a conversation, one per person who has sent any.
    ///
    /// # Errors
    /// Storage errors.
    async fn receipts(
        &self,
        conversation_id: ConversationId,
    ) -> RepoResult<Vec<(UserId, DateTime<Utc>)>>;
}
