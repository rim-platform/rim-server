use async_trait::async_trait;
#[cfg(any(test, feature = "mocks"))]
use mockall::automock;

use crate::ServiceResult;
use crate::read_state::dto::{
    DirectReadReceiptDto, DirectReadReceiptQuery, MarkAllAsReadCmd, MarkAsReadCmd, MarkAsUnreadCmd,
    SendReadReceiptCmd, UnreadCountDto, UnreadCountsQuery,
};

#[async_trait]
#[cfg_attr(any(test, feature = "mocks"), automock)]
pub trait ReadStateService: Send + Sync {
    async fn mark_as_read(&self, cmd: MarkAsReadCmd) -> ServiceResult<()>;

    /// Moves the actor's read marker back so that the message and every later one count as
    /// unread. Nothing becomes less unread: when they already count, the marker stays.
    /// Notifications already read stay read.
    ///
    /// # Errors
    /// The errors of a read of the conversation; `NotFound` for a message that does not exist, is
    /// deleted or is in another conversation; `Validation` for a thread reply, since replies are
    /// not counted as unread.
    async fn mark_as_unread(&self, cmd: MarkAsUnreadCmd) -> ServiceResult<()>;

    async fn mark_all_as_read(&self, cmd: MarkAllAsReadCmd) -> ServiceResult<()>;

    async fn get_unread_counts(
        &self,
        query: UnreadCountsQuery,
    ) -> ServiceResult<Vec<UnreadCountDto>>;

    /// Moves the actor's read receipt in a direct conversation forward to the newest top-level
    /// message by the other member sent at or before `read_up_to`, and tells both members. The
    /// receipt never moves back, and the read marker stays as it is.
    ///
    /// Returns whether the receipt moved. It does not while the actor has not accepted the
    /// message request for the conversation, or while either member blocks the other. Whether the
    /// actor wants to send receipts is the caller's to check.
    ///
    /// # Errors
    /// The errors of a read of the conversation; `Validation` unless it is a direct one.
    async fn send_read_receipt(&self, cmd: SendReadReceiptCmd) -> ServiceResult<bool>;

    /// Both members' read receipts in a direct conversation, without any while it stays out of
    /// the actor's list.
    ///
    /// # Errors
    /// The errors of a read of the conversation; `Validation` unless it is a direct one.
    async fn direct_read_receipt(
        &self,
        query: DirectReadReceiptQuery,
    ) -> ServiceResult<DirectReadReceiptDto>;
}
