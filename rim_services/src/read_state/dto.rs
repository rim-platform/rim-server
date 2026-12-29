use chrono::{DateTime, Utc};
use rim_core::conversation::model::ConversationId;
use rim_core::message::model::MessageId;
use rim_core::server::model::ServerId;

use crate::Actor;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnreadCountDto {
    pub conversation_id: ConversationId,
    pub count: i64,
    /// Messages sent after this time count as unread.
    pub unread_after: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct MarkAsReadCmd {
    pub actor: Actor,
    pub workspace_id: ServerId,
    pub conversation_id: ConversationId,
    pub read_at: DateTime<Utc>,
}

/// Marks a conversation unread from `message_id` on.
#[derive(Debug, Clone)]
pub struct MarkAsUnreadCmd {
    pub actor: Actor,
    pub workspace_id: ServerId,
    pub conversation_id: ConversationId,
    pub message_id: MessageId,
}

#[derive(Debug, Clone)]
pub struct MarkAllAsReadCmd {
    pub actor: Actor,
    pub workspace_id: ServerId,
}

/// Tells the other member of a direct conversation that the actor has read up to `read_up_to`.
#[derive(Debug, Clone)]
pub struct SendReadReceiptCmd {
    pub actor: Actor,
    pub workspace_id: ServerId,
    pub conversation_id: ConversationId,
    pub read_up_to: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct DirectReadReceiptQuery {
    pub actor: Actor,
    pub workspace_id: ServerId,
    pub conversation_id: ConversationId,
}

/// How far the two members of a direct conversation have told each other they have read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirectReadReceiptDto {
    /// The other member has read the messages sent up to this time; `None` when they sent no
    /// receipt.
    pub peer_read_up_to: Option<DateTime<Utc>>,
    /// The caller's own receipt; `None` when they sent none.
    pub my_read_up_to: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct UnreadCountsQuery {
    pub actor: Actor,
    pub workspace_id: ServerId,
}
