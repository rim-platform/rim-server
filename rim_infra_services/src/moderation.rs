//! Roles and moderation.
//!
//! [`DefaultModerationService`] implements role changes, kick, ban, timeout, slow mode, message
//! reports and the bulk delete of one person's channel messages. [`record_moderation_action`] is
//! the one place a moderation action is written to `command_audit_log`; the message service uses
//! it too, for moderator deletes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use tracing::info;

use rim_core::bot::repository::BotRepository;
use rim_core::conversation::model::{Conversation, ConversationId, ConversationType};
use rim_core::conversation::repository::ConversationRepository;
use rim_core::conversation_member::repository::ConversationMemberRepository;
use rim_core::macro_def::repository::MacroRepository;
use rim_core::message::repository::{AuthorChannelScope, MessageRepository};
use rim_core::message_attachment::repository::MessageAttachmentRepository;
use rim_core::moderation::model::{
    MemberTimeout, MessageReport, MessageReportStatus, NewMessageReport, ServerBan,
};
use rim_core::moderation::repository::ModerationRepository;
use rim_core::notification::repository::NotificationRepository;
use rim_core::pipeline::repository::PipelineRepository;
use rim_core::public_join_link::repository::PublicJoinLinkRepository;
use rim_core::repository::error::RepoErrorKind;
use rim_core::repository::pagination::Page;
use rim_core::server::model::ServerId;
use rim_core::server_member::model::{ServerMember, ServerMemberRole};
use rim_core::server_member::repository::ServerMemberRepository;
use rim_core::user::model::{UserHandle, UserId};
use rim_core::user::repository::UserRepository;
use rim_services::audit::dto::{AuditLogEntryDto, AuditOutcome};
use rim_services::audit::service::AuditLogService;
use rim_services::command::verb::TypedVerb;
use rim_services::conversation::dto::ConversationDto;
use rim_services::events::{EventObserver, Observers, WorkspaceEvent};
use rim_services::moderation::command::{
    AuthorizeReportAttachmentQuery, BanMemberCmd, ClearMessageFlagCmd, ClearTimeoutCmd,
    DeleteMemberMessagesCmd, GetReportQuery, KickMemberCmd, LeaveWorkspaceCmd, ListBansQuery,
    ListReportsQuery, MemberMessageCountsQuery, ReportMessageCmd, ResolveReportCmd,
    SetChannelPostingCmd, SetMemberRoleCmd, SetSlowModeCmd, TimeoutMemberCmd, UnbanMemberCmd,
};
use rim_services::moderation::dto::{
    DeletedMemberMessagesDto, MemberMessageCountsDto, MemberTimeoutDto, MessageReportDto,
    ReportAttachmentDto, ReportPageCursor, ServerBanDto,
};
use rim_services::moderation::service::ModerationService;
use rim_services::moderation::{
    FRANKED_CONTENT_RETENTION_DAYS, MAX_MEMBER_MESSAGES_PER_DELETE, MAX_SLOW_MODE_SECONDS,
    MAX_TIMEOUT_DAYS,
};
use rim_services::operator::OperatorCaller;
use rim_services::server_member::dto::ServerMemberDto;
use rim_services::{Actor, ServiceError, ServiceResult};

use crate::operator::require_operator;
use crate::util::{
    ConversationAccessRepos, ensure_conversation_in_server, ensure_conversation_member_access,
    ensure_not_archived,
};

/// Pseudo command ids under which moderation actions are recorded in `command_audit_log`, in
/// the style of `workspace.set_feature`. Some coincide with the ids of the builtin commands that
/// call the same service method; a command execution then has two rows, the generic command
/// row and this one (initiator `moderation`).
pub(crate) mod audit_ids {
    pub(crate) const KICK: &str = "admin.kick";
    pub(crate) const BAN: &str = "admin.ban";
    pub(crate) const UNBAN: &str = "admin.unban";
    pub(crate) const TIMEOUT: &str = "admin.timeout";
    pub(crate) const CLEAR_TIMEOUT: &str = "admin.clear_timeout";
    pub(crate) const SET_SLOW_MODE: &str = "chat.set_slow_mode";
    pub(crate) const SET_CHANNEL_POSTING: &str = "chat.set_channel_posting";
    pub(crate) const REPORT_MESSAGE: &str = "chat.report_message";
    pub(crate) const RESOLVE_REPORT: &str = "admin.resolve_report";
    pub(crate) const SET_MEMBER_ROLE: &str = "admin.set_member_role";
    pub(crate) const DELETE_MESSAGE: &str = "admin.delete_message";
    pub(crate) const CLEAR_MESSAGE_FLAG: &str = "admin.clear_message_flag";
    pub(crate) const DELETE_MEMBER_MESSAGES: &str = "admin.delete_member_messages";
    /// A moderator opened a verified report's content (initiator `e2ee`).
    pub(crate) const REPORT_VIEWED: &str = "e2ee.report_viewed";
    /// A member left the workspace (initiator `workspace`).
    pub(crate) const LEAVE: &str = "workspace.leave";
    pub(crate) const BOT_CREDENTIALS_REVOKED: &str = "bot.revoke_on_role_loss";
}

/// `initiator` column value of moderation audit rows.
pub(crate) const MODERATION_AUDIT_INITIATOR: &str = "moderation";

/// `initiator` column value of a member's own workspace actions: leaving, renaming.
pub(crate) const WORKSPACE_AUDIT_INITIATOR: &str = "workspace";

/// Longest accepted report reason, in characters.
const MAX_REPORT_REASON_CHARS: usize = 1000;
/// Longest accepted ban/timeout reason, in characters.
const MAX_MODERATION_REASON_CHARS: usize = 512;
/// Maximum page size for `list_reports`.
const MAX_REPORT_PAGE_LIMIT: u32 = 200;
/// Why the Owner may not leave.
const OWNER_CANNOT_LEAVE: &str =
    "the owner cannot leave a workspace; transfer ownership or delete the workspace first";
/// Why an account of this server does not leave its default workspace.
const DEFAULT_WORKSPACE_STAYS: &str =
    "you cannot leave this server's default workspace; every account here belongs to it";

/// One moderation action to audit.
pub(crate) struct ModerationAuditEntry {
    pub(crate) actor: UserId,
    pub(crate) server_id: ServerId,
    /// One of [`audit_ids`].
    pub(crate) command_id: &'static str,
    /// Ids and flags only; never free text (reasons, message bodies).
    pub(crate) args: serde_json::Value,
    pub(crate) dangerous: bool,
    pub(crate) typed_verb: TypedVerb,
}

/// The shared audit writer for every moderation action, whichever surface it came from
/// (GraphQL or a command): a `target: "audit"` tracing line and, when wired, a
/// `command_audit_log` row. A failed DB write is logged and swallowed; the action itself
/// already succeeded.
pub(crate) async fn record_moderation_action(
    audit_log_service: Option<&Arc<dyn AuditLogService>>,
    entry: ModerationAuditEntry,
) {
    record_audit_action(audit_log_service, entry, MODERATION_AUDIT_INITIATOR).await;
}

/// [`record_moderation_action`] for any `initiator`: the tracing line and, when wired, the
/// `command_audit_log` row.
pub(crate) async fn record_audit_action(
    audit_log_service: Option<&Arc<dyn AuditLogService>>,
    entry: ModerationAuditEntry,
    initiator: &str,
) {
    tracing::info!(
        target: "audit",
        event = "moderation_action",
        initiator,
        actor_id = %entry.actor,
        server_id = %entry.server_id,
        command_id = entry.command_id,
        args = %entry.args,
    );
    let Some(audit_svc) = audit_log_service else {
        return;
    };
    let row = AuditLogEntryDto {
        id: uuid::Uuid::now_v7(),
        actor_user_id: entry.actor.into(),
        server_id: entry.server_id.into(),
        command_id: entry.command_id.to_string(),
        initiator: initiator.to_string(),
        args_redacted: entry.args,
        sensitivity: "restricted".to_string(),
        dangerous: entry.dangerous,
        confirmation_kind: "none".to_string(),
        typed_verb: Some(entry.typed_verb),
        outcome: AuditOutcome::Success,
        error_kind: None,
        capability_check_outcome: None,
        confirmation_outcome: None,
        parent_audit_id: None,
        run_id: None,
        created_at: Utc::now(),
    };
    if let Err(e) = audit_svc.write_entry(row).await {
        tracing::warn!(
            event = "audit_db_write_failed",
            error = %e,
            command_id = entry.command_id,
            "audit DB write failed (tracing line already emitted)"
        );
    }
}

/// `Ok(())` when a member with `actor_role` may kick, ban or time out a member with
/// `target_role`: the actor must be Owner or Moderator, nobody targets the Owner, and a
/// Moderator cannot target another Moderator.
pub(crate) fn ensure_can_moderate(
    actor_role: ServerMemberRole,
    target_role: ServerMemberRole,
) -> ServiceResult<()> {
    if !actor_role.is_moderator() {
        return Err(ServiceError::PermissionDenied);
    }
    match (actor_role, target_role) {
        (_, ServerMemberRole::Owner) => Err(ServiceError::PermissionDenied),
        (ServerMemberRole::Moderator, ServerMemberRole::Moderator) => {
            Err(ServiceError::PermissionDenied)
        }
        _ => Ok(()),
    }
}

/// `Ok(())` when `actor_role` may move a member from `current` to `new`. Owner: any role but
/// `Owner`, on anyone but another Owner. Moderator: `Member` <-> `Guest` only.
pub(crate) fn ensure_can_set_role(
    actor_role: ServerMemberRole,
    current: ServerMemberRole,
    new: ServerMemberRole,
) -> ServiceResult<()> {
    if new == ServerMemberRole::Owner {
        return Err(ServiceError::Validation(
            "the owner role cannot be granted".to_string(),
        ));
    }
    let member_or_guest =
        |r: ServerMemberRole| matches!(r, ServerMemberRole::Member | ServerMemberRole::Guest);
    match actor_role {
        ServerMemberRole::Owner if current != ServerMemberRole::Owner => Ok(()),
        ServerMemberRole::Moderator if member_or_guest(current) && member_or_guest(new) => Ok(()),
        _ => Err(ServiceError::PermissionDenied),
    }
}

fn normalize_reason(reason: Option<String>, max_chars: usize) -> ServiceResult<Option<String>> {
    let Some(reason) = reason else {
        return Ok(None);
    };
    let trimmed = reason.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_chars {
        return Err(ServiceError::Validation(format!(
            "reason must be at most {max_chars} characters"
        )));
    }
    Ok(Some(trimmed.to_string()))
}

#[derive(Clone)]
pub struct ModerationRepos {
    pub server_member_repo: Arc<dyn ServerMemberRepository>,
    pub user_repo: Arc<dyn UserRepository>,
    pub conversation_repo: Arc<dyn ConversationRepository>,
    pub conversation_member_repo: Arc<dyn ConversationMemberRepository>,
    pub message_repo: Arc<dyn MessageRepository>,
    pub message_attachment_repo: Arc<dyn MessageAttachmentRepository>,
    pub moderation_repo: Arc<dyn ModerationRepository>,
    /// Drops a removed member's notifications for the workspace.
    pub notification_repo: Arc<dyn NotificationRepository>,
    /// Drops a removed member's macros in the workspace.
    pub macro_repo: Arc<dyn MacroRepository>,
    /// Drops the pipelines a removed member created in the workspace.
    pub pipeline_repo: Arc<dyn PipelineRepository>,
    /// Cancels a banned person's open join requests.
    pub public_join_link_repo: Arc<dyn PublicJoinLinkRepository>,
    /// Revokes the bot tokens and webhooks of someone who stops being an Owner or Moderator.
    pub bot_repo: Arc<dyn BotRepository>,
}

/// The `blobSha256` values (unpadded base64url) of a verified content's `attachments`. The
/// server never validated the content's shape, so anything unexpected yields nothing.
pub(crate) fn content_blob_hashes(content: &[u8]) -> Vec<Vec<u8>> {
    #[derive(serde::Deserialize)]
    struct Content {
        #[serde(default)]
        attachments: Vec<Entry>,
    }
    #[derive(serde::Deserialize)]
    struct Entry {
        #[serde(rename = "blobSha256")]
        blob_sha256: String,
    }
    let Ok(content) = serde_json::from_slice::<Content>(content) else {
        return Vec::new();
    };
    content
        .attachments
        .into_iter()
        .filter_map(|e| URL_SAFE_NO_PAD.decode(e.blob_sha256).ok())
        .collect()
}

/// Running totals of one `delete_member_messages` call.
#[derive(Debug, Default)]
struct BulkProgress {
    deleted: u64,
    channels: u64,
}

pub struct DefaultModerationService {
    repos: ModerationRepos,
    db: Option<sea_orm::DatabaseConnection>,
    observers: Observers,
    /// `None` in unit tests; the composition root always wires it.
    audit_log_service: Option<Arc<dyn AuditLogService>>,
    /// The relay's direct space, whose reports the instance operators handle. `None` where no
    /// direct space is wired.
    direct_space_id: Option<ServerId>,
    default_workspace: Option<Arc<dyn rim_services::default_workspace::DefaultWorkspaceService>>,
}

impl DefaultModerationService {
    pub fn new(repos: ModerationRepos, observers: Observers) -> Self {
        Self {
            repos,
            db: None,
            observers,
            audit_log_service: None,
            direct_space_id: None,
            default_workspace: None,
        }
    }

    pub fn with_database(mut self, db: sea_orm::DatabaseConnection) -> Self {
        self.db = Some(db);
        self
    }

    pub fn with_default_workspace(
        mut self,
        service: Arc<dyn rim_services::default_workspace::DefaultWorkspaceService>,
    ) -> Self {
        self.default_workspace = Some(service);
        self
    }

    /// Let the instance operators list, view and resolve the reports of the direct space.
    pub fn with_direct_space(mut self, direct_space_id: Option<ServerId>) -> Self {
        self.direct_space_id = direct_space_id;
        self
    }

    pub fn with_audit_log_service(mut self, audit_log_service: Arc<dyn AuditLogService>) -> Self {
        self.audit_log_service = Some(audit_log_service);
        self
    }

    async fn audit(&self, entry: ModerationAuditEntry) {
        record_moderation_action(self.audit_log_service.as_ref(), entry).await;
    }

    fn access_repos(&self) -> ConversationAccessRepos<'_> {
        ConversationAccessRepos::from_arcs(
            &self.repos.server_member_repo,
            &self.repos.conversation_repo,
            &self.repos.conversation_member_repo,
        )
    }

    /// The actor's membership; `PermissionDenied` for a non-member.
    async fn actor_member(
        &self,
        server_id: ServerId,
        actor: UserId,
    ) -> ServiceResult<ServerMember> {
        self.repos
            .server_member_repo
            .get_member(server_id, actor)
            .await?
            .ok_or(ServiceError::PermissionDenied)
    }

    /// The actor's membership, which must be Owner or Moderator.
    async fn actor_moderator(
        &self,
        server_id: ServerId,
        actor: UserId,
    ) -> ServiceResult<ServerMember> {
        let member = self.actor_member(server_id, actor).await?;
        if !member.member_role.is_moderator() {
            return Err(ServiceError::PermissionDenied);
        }
        Ok(member)
    }

    /// `Ok(())` when `actor` handles the reports of `server_id`: an instance operator for the
    /// direct space, where everyone is a guest, and an Owner or Moderator for any other
    /// workspace.
    ///
    /// # Errors
    /// `Forbidden` for anyone but an operator in the direct space, `PermissionDenied` for
    /// anyone but an Owner or Moderator elsewhere.
    async fn ensure_report_moderator(
        &self,
        server_id: ServerId,
        actor: Actor,
    ) -> ServiceResult<()> {
        if self.direct_space_id == Some(server_id) {
            return require_operator(self.repos.user_repo.as_ref(), OperatorCaller::User(actor))
                .await;
        }
        self.actor_moderator(server_id, actor.user_id).await?;
        Ok(())
    }

    /// Shared prologue of kick/ban/timeout: the actor is a moderator, does not target
    /// themselves, and may act on the target (when the target is a member). Returns the
    /// target's membership, if any.
    async fn authorize_target(
        &self,
        server_id: ServerId,
        actor: UserId,
        target: UserId,
    ) -> ServiceResult<Option<ServerMember>> {
        let actor_member = self.actor_moderator(server_id, actor).await?;
        if actor == target {
            return Err(ServiceError::Validation(
                "you cannot moderate yourself".to_string(),
            ));
        }
        let target_member = self
            .repos
            .server_member_repo
            .get_member(server_id, target)
            .await?;
        if let Some(target_member) = &target_member {
            ensure_can_moderate(actor_member.member_role, target_member.member_role)?;
        }
        Ok(target_member)
    }

    /// Prologue of the bulk delete and its count: a workspace other than the direct space, then
    /// [`Self::authorize_target`]; a target who is no member must still be a known user.
    /// Returns the target's membership, if any.
    ///
    /// # Errors
    /// `Validation` in the direct space or for oneself, `PermissionDenied` as
    /// [`Self::authorize_target`], `NotFound` for an unknown user.
    async fn authorize_bulk_target(
        &self,
        server_id: ServerId,
        actor: UserId,
        target: UserId,
    ) -> ServiceResult<Option<ServerMember>> {
        crate::util::ensure_workspace_features(self.direct_space_id, server_id)?;
        let member = self.authorize_target(server_id, actor, target).await?;
        if member.is_none() && self.repos.user_repo.get_by_id(target).await?.is_none() {
            return Err(ServiceError::NotFound);
        }
        Ok(member)
    }

    /// Deletes the target's messages channel by channel, in `ids` order, until the per-call cap
    /// is reached: one statement per channel, then its unread notifications go and one
    /// `MessagesDeleted` is emitted. Channels missing from `convs` are skipped. `progress` holds
    /// what was deleted even when an error stops the loop.
    ///
    /// # Errors
    /// A repository failure while deleting or listing a channel's members.
    async fn delete_in_batches(
        &self,
        cmd: &DeleteMemberMessagesCmd,
        ids: &[ConversationId],
        convs: &HashMap<ConversationId, Conversation>,
        progress: &mut BulkProgress,
    ) -> ServiceResult<()> {
        for id in ids {
            let budget = u64::from(MAX_MEMBER_MESSAGES_PER_DELETE).saturating_sub(progress.deleted);
            if budget == 0 {
                break;
            }
            let Some(conv) = convs.get(id) else {
                continue;
            };
            let budget = u32::try_from(budget).unwrap_or(MAX_MEMBER_MESSAGES_PER_DELETE);
            let deleted = self
                .repos
                .message_repo
                .soft_delete_author_channel_messages(*id, cmd.user_id, cmd.since, budget)
                .await?;
            if deleted.is_empty() {
                continue;
            }
            progress.deleted += deleted.len() as u64;
            progress.channels += 1;
            let message_ids: Vec<_> = deleted.iter().map(|m| m.id).collect();
            if let Err(e) = self
                .repos
                .notification_repo
                .delete_unread_for_messages(&message_ids)
                .await
            {
                tracing::warn!(
                    error = %e,
                    conversation_id = %id,
                    "unread notifications of deleted messages not removed"
                );
            }
            let mut thread_ids: Vec<_> = deleted.iter().filter_map(|m| m.thread_id).collect();
            thread_ids.sort_by_key(|t| uuid::Uuid::from(*t));
            thread_ids.dedup();
            let member_user_ids = self
                .repos
                .conversation_member_repo
                .list_member_ids(*id)
                .await?;
            self.observers.emit(WorkspaceEvent::MessagesDeleted {
                workspace_id: cmd.server_id,
                conversation_id: *id,
                conversation_type: conv.conversation_type.as_str().to_string(),
                member_user_ids,
                is_private: conv.is_private,
                message_ids,
                thread_ids,
            });
        }
        Ok(())
    }

    /// Revoke the bot tokens and incoming webhooks of `server_id` that `user_id` may still hold,
    /// as they stop being an Owner or Moderator there or leave it: those of the bots they created
    /// and those they created for any bot. Recorded in the workspace's audit log as `actor`'s
    /// action when there were any.
    async fn revoke_bot_credentials(
        &self,
        actor: UserId,
        server_id: ServerId,
        user_id: UserId,
    ) -> ServiceResult<()> {
        let revoked = self
            .repos
            .bot_repo
            .revoke_held_by(user_id, Some(server_id), Utc::now())
            .await?;
        if revoked.is_empty() {
            return Ok(());
        }
        info!(
            target: "audit",
            event = "bot_credentials_revoked",
            server_id = %server_id,
            user_id = %user_id,
            tokens = revoked.tokens,
            webhooks = revoked.webhooks,
            "bot tokens and webhooks revoked with their holder's role"
        );
        self.audit(ModerationAuditEntry {
            actor,
            server_id,
            command_id: audit_ids::BOT_CREDENTIALS_REVOKED,
            args: serde_json::json!({
                "user_id": user_id.to_string(),
                "tokens": revoked.tokens,
                "webhooks": revoked.webhooks,
            }),
            dangerous: false,
            typed_verb: TypedVerb::Delete,
        })
        .await;
        Ok(())
    }

    /// Removes the user from the workspace (a kick, a ban or their own leave, by `actor`) and
    /// from every conversation of it (so a later re-join does not restore private-channel
    /// access), deletes their notifications, macros and pipelines there, then announces
    /// `MemberLeft`. The bot tokens and webhooks they may hold there are revoked first, so a
    /// removal that fails part way leaves none of them working.
    async fn remove_from_workspace(
        &self,
        actor: UserId,
        server_id: ServerId,
        user_id: UserId,
        cause: &str,
        until: Option<DateTime<Utc>>,
        reason: Option<String>,
    ) -> ServiceResult<()> {
        self.revoke_bot_credentials(actor, server_id, user_id)
            .await?;
        self.repos
            .server_member_repo
            .remove_member(server_id, user_id)
            .await?;
        let joined = self
            .repos
            .conversation_repo
            .list_joined_conversation_ids(server_id, user_id)
            .await?;
        let pending = self
            .repos
            .conversation_member_repo
            .list_pending_conversation_ids(user_id)
            .await?;
        let pending_here: Vec<ConversationId> = if pending.is_empty() {
            Vec::new()
        } else {
            self.repos
                .conversation_repo
                .get_by_ids(&pending)
                .await?
                .into_iter()
                .filter(|c| c.server_id == server_id)
                .map(|c| c.id)
                .collect()
        };
        for conversation_id in joined.iter().chain(&pending_here) {
            match self
                .repos
                .conversation_member_repo
                .remove_member(*conversation_id, user_id)
                .await
            {
                Ok(()) => {}
                Err(e) if matches!(e.kind(), RepoErrorKind::NotFound) => {}
                Err(e) => return Err(e.into()),
            }
        }
        self.repos
            .notification_repo
            .delete_for_user_in_server(user_id, server_id)
            .await?;
        self.repos
            .macro_repo
            .delete_for_user(server_id, user_id)
            .await?;
        self.repos
            .pipeline_repo
            .delete_for_user(server_id, user_id)
            .await?;
        self.observers.emit(WorkspaceEvent::MemberLeft {
            workspace_id: server_id,
            user_id,
            cause: Some(cause.to_string()),
            until,
            reason,
        });
        // The user's devices are now waiting to be removed from encrypted groups.
        let encrypted: Vec<_> = self
            .repos
            .conversation_repo
            .get_by_ids(&joined)
            .await?
            .into_iter()
            .filter(Conversation::is_encrypted)
            .map(|c| c.id)
            .collect();
        if encrypted.is_empty() {
            return Ok(());
        }
        let mut members = self
            .repos
            .conversation_member_repo
            .list_member_ids_for_conversations(&encrypted)
            .await?;
        for conversation_id in encrypted {
            self.observers.emit(WorkspaceEvent::MlsMembershipChanged {
                workspace_id: server_id,
                conversation_id,
                member_user_ids: members.remove(&conversation_id).unwrap_or_default(),
            });
        }
        Ok(())
    }

    async fn to_conversation_dto(
        &self,
        conversation: Conversation,
    ) -> ServiceResult<ConversationDto> {
        let member_ids = self
            .repos
            .conversation_member_repo
            .list_member_ids(conversation.id)
            .await?;
        let pending_member_ids = if conversation.is_encrypted() {
            self.repos
                .conversation_member_repo
                .list_pending_member_ids(conversation.id)
                .await?
        } else {
            Vec::new()
        };
        Ok(ConversationDto {
            id: conversation.id,
            server_id: conversation.server_id,
            conversation_type: conversation.conversation_type,
            title: conversation.title,
            topic: conversation.topic,
            member_ids,
            pending_member_ids,
            is_private: conversation.is_private,
            archived_at: conversation.archived_at,
            created_by: conversation.created_by,
            slow_mode_seconds: conversation.slow_mode_seconds,
            posting_policy: conversation.posting_policy,
            posting_allows_threads: conversation.posting_allows_threads,
            encrypted_at: conversation.encrypted_at,
        })
    }

    async fn member_dto(&self, member: ServerMember) -> ServiceResult<ServerMemberDto> {
        let user = self
            .repos
            .user_repo
            .get_by_id(member.user_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        let timeout_until = self
            .repos
            .moderation_repo
            .get_active_timeout(member.server_id, member.user_id, Utc::now())
            .await?
            .map(|t| t.until);
        Ok(ServerMemberDto {
            server_id: member.server_id,
            user_id: member.user_id,
            username: user.username,
            display_name: user.display_name,
            avatar_url: user.avatar_url,
            status_text: user.status_text,
            bio: user.bio,
            member_role: member.member_role,
            joined_at: member.joined_at,
            timeout_until,
            timeout_reason: None,
            principal_id: user.principal_id,
            is_bot: user.is_bot,
        })
    }

    /// Reports with the message details the moderator may see: the body and author only when
    /// the moderator can read the conversation (public channel, or conversation member); the
    /// author, send time and franking details of a verified franked report in any case. The
    /// verified content itself is left out. A report of the direct space, which only an
    /// instance operator gets this far with, also shows the author, send time and text of the
    /// one reported message when it is not encrypted, and the author's principal id whenever
    /// the author is shown.
    async fn reports_with_messages(
        &self,
        moderator: UserId,
        reports: Vec<MessageReport>,
    ) -> ServiceResult<Vec<MessageReportDto>> {
        let conversation_ids: Vec<ConversationId> = reports
            .iter()
            .map(|r| r.conversation_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let conversations: HashMap<ConversationId, Conversation> = self
            .repos
            .conversation_repo
            .get_by_ids(&conversation_ids)
            .await?
            .into_iter()
            .map(|c| (c.id, c))
            .collect();
        let mut readable: HashSet<ConversationId> = HashSet::new();
        for (id, conversation) in &conversations {
            if conversation.is_public_channel()
                || self
                    .repos
                    .conversation_member_repo
                    .is_member(*id, moderator)
                    .await?
            {
                readable.insert(*id);
            }
        }
        let in_direct_space = |r: &MessageReport| self.direct_space_id == Some(r.server_id);
        let shown_message_ids: Vec<_> = reports
            .iter()
            .filter(|r| {
                readable.contains(&r.conversation_id) || r.franked.is_some() || in_direct_space(r)
            })
            .map(|r| r.message_id)
            .collect();
        let messages = if shown_message_ids.is_empty() {
            HashMap::new()
        } else {
            self.repos
                .message_repo
                .get_by_ids(&shown_message_ids)
                .await?
        };
        let direct_authors: Vec<UserId> = reports
            .iter()
            .filter(|r| in_direct_space(r))
            .filter_map(|r| messages.get(&r.message_id).map(|m| m.sent_by))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let principals: HashMap<UserId, String> = if direct_authors.is_empty() {
            HashMap::new()
        } else {
            self.repos
                .user_repo
                .get_by_ids(&direct_authors)
                .await?
                .into_iter()
                .filter_map(|u| u.principal_id.map(|p| (u.id, p)))
                .collect()
        };

        Ok(reports
            .into_iter()
            .map(|report| {
                let is_readable = readable.contains(&report.conversation_id);
                let direct = in_direct_space(&report);
                let message = messages.get(&report.message_id).cloned();
                let franked = report.franked.clone();
                let resolved_at = report.resolved_at;
                let mut dto = MessageReportDto::without_message(report);
                dto.message_readable = is_readable;
                if let Some(message) = message {
                    let plaintext_here = direct && message.encryption.is_none();
                    if is_readable || franked.is_some() || plaintext_here {
                        dto.message_author_id = Some(message.sent_by);
                        dto.message_sent_at = Some(message.sent_at);
                        if direct {
                            dto.message_author_principal_id =
                                principals.get(&message.sent_by).cloned();
                        }
                        dto.message_text = if message.is_deleted || !(is_readable || plaintext_here)
                        {
                            None
                        } else {
                            message.text
                        };
                    }
                }
                if let Some(franked) = franked {
                    dto.franking_verified_at = Some(franked.verified_at);
                    dto.franked_sender_device_id = franked.sender_device_id;
                    dto.franked_content_expires_at = resolved_at
                        .map(|at| at + chrono::Duration::days(FRANKED_CONTENT_RETENTION_DAYS));
                }
                dto
            })
            .collect())
    }

    /// The report, which must belong to a workspace whose reports `actor` handles.
    async fn moderated_report(
        &self,
        actor: Actor,
        report_id: rim_core::moderation::model::MessageReportId,
    ) -> ServiceResult<MessageReport> {
        let report = self
            .repos
            .moderation_repo
            .get_report(report_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        self.ensure_report_moderator(report.server_id, actor)
            .await?;
        Ok(report)
    }
}

#[async_trait]
impl ModerationService for DefaultModerationService {
    async fn set_member_role(&self, cmd: SetMemberRoleCmd) -> ServiceResult<ServerMemberDto> {
        let actor_member = self.actor_member(cmd.server_id, cmd.actor.user_id).await?;
        if !actor_member.member_role.is_moderator() {
            return Err(ServiceError::PermissionDenied);
        }
        if cmd.user_id == cmd.actor.user_id {
            return Err(ServiceError::Validation(
                "you cannot change your own role".to_string(),
            ));
        }
        let target = self
            .repos
            .server_member_repo
            .get_member(cmd.server_id, cmd.user_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        ensure_can_set_role(actor_member.member_role, target.member_role, cmd.role)?;

        if target.member_role == cmd.role {
            return self.member_dto(target).await;
        }
        if target.member_role.is_guest()
            && self
                .repos
                .user_repo
                .get_by_id(target.user_id)
                .await?
                .is_some_and(|user| user.is_bot)
        {
            return Err(ServiceError::Validation(
                "a bot stays a guest of its workspace".to_string(),
            ));
        }
        let previous = target.member_role;
        // Before the change, so a change that fails part way leaves none of them working.
        if previous.is_moderator() && !cmd.role.is_moderator() {
            self.revoke_bot_credentials(cmd.actor.user_id, cmd.server_id, cmd.user_id)
                .await?;
        }
        self.repos
            .server_member_repo
            .change_member_role(cmd.server_id, cmd.user_id, cmd.role)
            .await?;
        info!(
            server_id = %cmd.server_id,
            user_id = %cmd.user_id,
            role = cmd.role.as_str(),
            "changed member role"
        );

        self.audit(ModerationAuditEntry {
            actor: cmd.actor.user_id,
            server_id: cmd.server_id,
            command_id: audit_ids::SET_MEMBER_ROLE,
            args: serde_json::json!({
                "user_id": cmd.user_id.to_string(),
                "previous_role": previous.as_str(),
                "role": cmd.role.as_str(),
            }),
            dangerous: true,
            typed_verb: TypedVerb::Configure,
        })
        .await;
        self.observers.emit(WorkspaceEvent::MemberRoleChanged {
            workspace_id: cmd.server_id,
            user_id: cmd.user_id,
            role: cmd.role.as_str().to_string(),
        });

        self.member_dto(ServerMember {
            member_role: cmd.role,
            ..target
        })
        .await
    }

    async fn kick(&self, cmd: KickMemberCmd) -> ServiceResult<()> {
        let reason = normalize_reason(cmd.reason, MAX_MODERATION_REASON_CHARS)?;
        let target = self
            .authorize_target(cmd.server_id, cmd.actor.user_id, cmd.user_id)
            .await?;
        if target.is_none() {
            return Err(ServiceError::NotFound);
        }
        self.remove_from_workspace(
            cmd.actor.user_id,
            cmd.server_id,
            cmd.user_id,
            "kick",
            None,
            reason.clone(),
        )
        .await?;
        info!(server_id = %cmd.server_id, user_id = %cmd.user_id, "kicked member");

        self.audit(ModerationAuditEntry {
            actor: cmd.actor.user_id,
            server_id: cmd.server_id,
            command_id: audit_ids::KICK,
            args: serde_json::json!({
                "user_id": cmd.user_id.to_string(),
                "has_reason": reason.is_some(),
            }),
            dangerous: true,
            typed_verb: TypedVerb::Delete,
        })
        .await;
        Ok(())
    }

    async fn leave(&self, cmd: LeaveWorkspaceCmd) -> ServiceResult<()> {
        crate::util::ensure_workspace_features(self.direct_space_id, cmd.server_id)?;
        let member = self.actor_member(cmd.server_id, cmd.actor.user_id).await?;
        if member.member_role == ServerMemberRole::Owner {
            return Err(ServiceError::Validation(OWNER_CANNOT_LEAVE.to_string()));
        }
        if let Some(default_workspace) = &self.default_workspace
            && default_workspace.current().await? == Some(cmd.server_id)
            && self
                .repos
                .user_repo
                .get_by_id(cmd.actor.user_id)
                .await?
                .is_none_or(|user| matches!(user.handle, UserHandle::Local))
        {
            return Err(ServiceError::Validation(
                DEFAULT_WORKSPACE_STAYS.to_string(),
            ));
        }
        self.remove_from_workspace(
            cmd.actor.user_id,
            cmd.server_id,
            cmd.actor.user_id,
            "left",
            None,
            None,
        )
        .await?;
        info!(server_id = %cmd.server_id, user_id = %cmd.actor.user_id, "member left");
        record_audit_action(
            self.audit_log_service.as_ref(),
            ModerationAuditEntry {
                actor: cmd.actor.user_id,
                server_id: cmd.server_id,
                command_id: audit_ids::LEAVE,
                args: serde_json::json!({ "role": member.member_role.as_str() }),
                dangerous: false,
                typed_verb: TypedVerb::Delete,
            },
            WORKSPACE_AUDIT_INITIATOR,
        )
        .await;
        Ok(())
    }

    async fn ban(&self, cmd: BanMemberCmd) -> ServiceResult<ServerBanDto> {
        let reason = normalize_reason(cmd.reason, MAX_MODERATION_REASON_CHARS)?;
        let now = Utc::now();
        if cmd.expires_at.is_some_and(|at| at <= now) {
            return Err(ServiceError::Validation(
                "ban expiry must be in the future".to_string(),
            ));
        }
        let target = self
            .authorize_target(cmd.server_id, cmd.actor.user_id, cmd.user_id)
            .await?;
        if target.is_none() && self.repos.user_repo.get_by_id(cmd.user_id).await?.is_none() {
            return Err(ServiceError::NotFound);
        }

        // Record the ban before removing the member, so a concurrent re-join attempt already
        // sees it.
        let ban = self
            .repos
            .moderation_repo
            .upsert_ban(ServerBan {
                server_id: cmd.server_id,
                user_id: cmd.user_id,
                reason,
                banned_by: Some(cmd.actor.user_id),
                created_at: now,
                expires_at: cmd.expires_at,
            })
            .await?;
        if target.is_some() {
            self.remove_from_workspace(
                cmd.actor.user_id,
                cmd.server_id,
                cmd.user_id,
                "ban",
                ban.expires_at,
                ban.reason.clone(),
            )
            .await?;
        }
        // The ban is stored; a request left open is refused at acceptance by the ban check.
        if let Err(e) = crate::public_join_link::cancel_requests_on_ban(
            self.repos.public_join_link_repo.as_ref(),
            self.repos.server_member_repo.as_ref(),
            &self.observers,
            cmd.server_id,
            cmd.user_id,
        )
        .await
        {
            tracing::warn!(error = %e, server_id = %cmd.server_id, "join requests not cancelled on ban");
        }
        self.observers.emit(WorkspaceEvent::MemberBanChanged {
            workspace_id: cmd.server_id,
            user_id: cmd.user_id,
        });
        info!(server_id = %cmd.server_id, user_id = %cmd.user_id, "banned user");

        self.audit(ModerationAuditEntry {
            actor: cmd.actor.user_id,
            server_id: cmd.server_id,
            command_id: audit_ids::BAN,
            args: serde_json::json!({
                "user_id": cmd.user_id.to_string(),
                "expires_at": cmd.expires_at.map(|t| t.to_rfc3339()),
                "was_member": target.is_some(),
                "has_reason": ban.reason.is_some(),
            }),
            dangerous: true,
            typed_verb: TypedVerb::Delete,
        })
        .await;
        Ok(ban.into())
    }

    async fn unban(&self, cmd: UnbanMemberCmd) -> ServiceResult<bool> {
        self.actor_moderator(cmd.server_id, cmd.actor.user_id)
            .await?;
        let scope = match &self.db {
            Some(db) => Some(
                rim_infra_db::begin_transaction(db)
                    .await
                    .map_err(ServiceError::internal)?,
            ),
            None => None,
        };
        let transaction_repos = scope
            .as_ref()
            .map(|scope| crate::repos::AppRepos::with_handle(&scope.handle()));
        let repos = transaction_repos
            .as_ref()
            .map(|repos| repos.for_moderation())
            .unwrap_or_else(|| self.repos.clone());
        let existed = repos
            .moderation_repo
            .delete_ban(cmd.server_id, cmd.user_id)
            .await?;
        let mut restored = false;
        let mut joined_user = None;
        if existed
            && let Some(default) = &self.default_workspace
            && default.current().await? == Some(cmd.server_id)
            && let Some(user) = repos.user_repo.get_by_id(cmd.user_id).await?
            && matches!(user.handle, UserHandle::Local)
        {
            if let Some(transaction_repos) = &transaction_repos {
                restored = crate::default_workspace::join(
                    &transaction_repos.for_auth().signup_repos(),
                    &crate::default_workspace::DefaultWorkspace::Fixed(cmd.server_id),
                    cmd.user_id,
                )
                .await?
                .is_some();
                if restored {
                    joined_user = Some(user);
                }
            } else {
                restored = default.join(cmd.user_id).await?.is_some();
            }
        }
        if let Some(scope) = scope {
            scope.commit().await.map_err(ServiceError::internal)?;
        }
        if let Some(user) = joined_user {
            crate::default_workspace::announce(
                Some(cmd.server_id),
                cmd.user_id,
                &user.username,
                &self.observers,
            );
        }
        if existed {
            self.observers.emit(WorkspaceEvent::MemberBanChanged {
                workspace_id: cmd.server_id,
                user_id: cmd.user_id,
            });
            self.audit(ModerationAuditEntry {
                actor: cmd.actor.user_id,
                server_id: cmd.server_id,
                command_id: audit_ids::UNBAN,
                args: serde_json::json!({ "user_id": cmd.user_id.to_string(), "restored_default_workspace": restored }),
                dangerous: false,
                typed_verb: TypedVerb::Write,
            }).await;
        }
        Ok(existed)
    }

    async fn member_ban(
        &self,
        actor: Actor,
        server_id: ServerId,
        user_id: UserId,
    ) -> ServiceResult<Option<ServerBanDto>> {
        if self.direct_space_id == Some(server_id) {
            return Ok(None);
        }
        let member = self
            .repos
            .server_member_repo
            .get_member(server_id, actor.user_id)
            .await?
            .ok_or(ServiceError::PermissionDenied)?;
        let mut ban = self
            .repos
            .moderation_repo
            .get_active_ban(server_id, user_id, Utc::now())
            .await?;
        if !member.member_role.is_moderator()
            && let Some(ban) = &mut ban
        {
            ban.reason = None;
        }
        Ok(ban.map(Into::into))
    }

    async fn list_bans(&self, query: ListBansQuery) -> ServiceResult<Vec<ServerBanDto>> {
        self.actor_moderator(query.server_id, query.actor.user_id)
            .await?;
        Ok(self
            .repos
            .moderation_repo
            .list_active_bans(query.server_id, Utc::now())
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    async fn timeout(&self, cmd: TimeoutMemberCmd) -> ServiceResult<MemberTimeoutDto> {
        let reason = normalize_reason(cmd.reason, MAX_MODERATION_REASON_CHARS)?;
        let now = Utc::now();
        if cmd.until <= now {
            return Err(ServiceError::Validation(
                "timeout end must be in the future".to_string(),
            ));
        }
        if cmd.until > now + chrono::Duration::days(MAX_TIMEOUT_DAYS) {
            return Err(ServiceError::Validation(format!(
                "a timeout can last at most {MAX_TIMEOUT_DAYS} days"
            )));
        }
        let target = self
            .authorize_target(cmd.server_id, cmd.actor.user_id, cmd.user_id)
            .await?;
        if target.is_none() {
            return Err(ServiceError::NotFound);
        }
        let timeout = self
            .repos
            .moderation_repo
            .upsert_timeout(MemberTimeout {
                server_id: cmd.server_id,
                user_id: cmd.user_id,
                until: cmd.until,
                reason,
                set_by: Some(cmd.actor.user_id),
                created_at: now,
            })
            .await?;
        info!(server_id = %cmd.server_id, user_id = %cmd.user_id, until = %cmd.until, "timed out member");
        self.observers.emit(WorkspaceEvent::MemberTimeoutChanged {
            workspace_id: cmd.server_id,
            user_id: cmd.user_id,
            until: Some(timeout.until),
            reason: timeout.reason.clone(),
        });

        self.audit(ModerationAuditEntry {
            actor: cmd.actor.user_id,
            server_id: cmd.server_id,
            command_id: audit_ids::TIMEOUT,
            args: serde_json::json!({
                "user_id": cmd.user_id.to_string(),
                "until": cmd.until.to_rfc3339(),
                "has_reason": timeout.reason.is_some(),
            }),
            dangerous: false,
            typed_verb: TypedVerb::Write,
        })
        .await;
        Ok(timeout.into())
    }

    async fn clear_timeout(&self, cmd: ClearTimeoutCmd) -> ServiceResult<bool> {
        self.authorize_target(cmd.server_id, cmd.actor.user_id, cmd.user_id)
            .await?;
        let active = self
            .repos
            .moderation_repo
            .get_active_timeout(cmd.server_id, cmd.user_id, Utc::now())
            .await?
            .is_some();
        // Deletes expired rows too (opportunistic cleanup).
        self.repos
            .moderation_repo
            .delete_timeout(cmd.server_id, cmd.user_id)
            .await?;
        if active {
            self.observers.emit(WorkspaceEvent::MemberTimeoutChanged {
                workspace_id: cmd.server_id,
                user_id: cmd.user_id,
                until: None,
                reason: None,
            });
            self.audit(ModerationAuditEntry {
                actor: cmd.actor.user_id,
                server_id: cmd.server_id,
                command_id: audit_ids::CLEAR_TIMEOUT,
                args: serde_json::json!({ "user_id": cmd.user_id.to_string() }),
                dangerous: false,
                typed_verb: TypedVerb::Write,
            })
            .await;
        }
        Ok(active)
    }

    async fn set_slow_mode(&self, cmd: SetSlowModeCmd) -> ServiceResult<ConversationDto> {
        if !(0..=MAX_SLOW_MODE_SECONDS).contains(&cmd.seconds) {
            return Err(ServiceError::Validation(format!(
                "slow mode must be between 0 and {MAX_SLOW_MODE_SECONDS} seconds"
            )));
        }
        // Role first: a non-moderator learns nothing about which ids exist (same rule as
        // archiving).
        self.actor_moderator(cmd.server_id, cmd.actor.user_id)
            .await?;
        let conversation = ensure_conversation_in_server(
            self.repos.conversation_repo.as_ref(),
            cmd.conversation_id,
            cmd.server_id,
        )
        .await?;
        if conversation.conversation_type != ConversationType::Channel {
            return Err(ServiceError::Validation(
                "slow mode applies to channels only".to_string(),
            ));
        }
        ensure_not_archived(&conversation)?;

        if conversation.slow_mode_seconds == cmd.seconds {
            return self.to_conversation_dto(conversation).await;
        }
        let updated = self
            .repos
            .conversation_repo
            .set_slow_mode(conversation.id, cmd.seconds)
            .await?;
        info!(conversation_id = %updated.id, seconds = cmd.seconds, "set slow mode");

        self.audit(ModerationAuditEntry {
            actor: cmd.actor.user_id,
            server_id: cmd.server_id,
            command_id: audit_ids::SET_SLOW_MODE,
            args: serde_json::json!({
                "conversation_id": cmd.conversation_id.to_string(),
                "seconds": cmd.seconds,
            }),
            dangerous: false,
            typed_verb: TypedVerb::Configure,
        })
        .await;

        let dto = self.to_conversation_dto(updated).await?;
        self.observers.emit(WorkspaceEvent::ConversationUpdated {
            workspace_id: dto.server_id,
            conversation_id: dto.id,
            conversation_type: dto.conversation_type.as_str().to_string(),
            is_private: dto.is_private,
            member_user_ids: dto.member_ids.clone(),
        });
        Ok(dto)
    }

    async fn set_channel_posting(
        &self,
        cmd: SetChannelPostingCmd,
    ) -> ServiceResult<ConversationDto> {
        // Role first: a non-moderator learns nothing about which ids exist (same rule as
        // archiving).
        self.actor_moderator(cmd.server_id, cmd.actor.user_id)
            .await?;
        let conversation = ensure_conversation_in_server(
            self.repos.conversation_repo.as_ref(),
            cmd.conversation_id,
            cmd.server_id,
        )
        .await?;
        if conversation.conversation_type != ConversationType::Channel {
            return Err(ServiceError::Validation(
                "posting permissions apply to channels only".to_string(),
            ));
        }
        ensure_not_archived(&conversation)?;

        if conversation.posting_policy == cmd.policy
            && conversation.posting_allows_threads == cmd.allows_threads
        {
            return self.to_conversation_dto(conversation).await;
        }
        let updated = self
            .repos
            .conversation_repo
            .set_posting(conversation.id, cmd.policy, cmd.allows_threads)
            .await?;
        info!(
            conversation_id = %updated.id,
            policy = cmd.policy.as_str(),
            allows_threads = cmd.allows_threads,
            "set channel posting"
        );

        self.audit(ModerationAuditEntry {
            actor: cmd.actor.user_id,
            server_id: cmd.server_id,
            command_id: audit_ids::SET_CHANNEL_POSTING,
            args: serde_json::json!({
                "conversation_id": cmd.conversation_id.to_string(),
                "policy": cmd.policy.as_str(),
                "allows_threads": cmd.allows_threads,
            }),
            dangerous: false,
            typed_verb: TypedVerb::Configure,
        })
        .await;

        let dto = self.to_conversation_dto(updated).await?;
        self.observers.emit(WorkspaceEvent::ConversationUpdated {
            workspace_id: dto.server_id,
            conversation_id: dto.id,
            conversation_type: dto.conversation_type.as_str().to_string(),
            is_private: dto.is_private,
            member_user_ids: dto.member_ids.clone(),
        });
        Ok(dto)
    }

    async fn report_message(&self, cmd: ReportMessageCmd) -> ServiceResult<MessageReportDto> {
        let reason = cmd.reason.trim();
        if reason.is_empty() {
            return Err(ServiceError::Validation(
                "a report needs a reason".to_string(),
            ));
        }
        if reason.chars().count() > MAX_REPORT_REASON_CHARS {
            return Err(ServiceError::Validation(format!(
                "reason must be at most {MAX_REPORT_REASON_CHARS} characters"
            )));
        }
        // Anyone who can read the message may report it (guests only where they are members).
        ensure_conversation_member_access(
            self.access_repos(),
            cmd.actor.user_id,
            cmd.server_id,
            cmd.conversation_id,
        )
        .await?;
        let message = self
            .repos
            .message_repo
            .get_by_id(cmd.message_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        if message.conversation_id != cmd.conversation_id {
            return Err(ServiceError::NotFound);
        }
        if message.is_deleted {
            return Err(ServiceError::Validation(
                "cannot report a deleted message".to_string(),
            ));
        }
        if message.encryption.is_some() {
            return Err(ServiceError::Validation(
                "an encrypted message is reported with reportEncryptedMessage".to_string(),
            ));
        }

        let report = match self
            .repos
            .moderation_repo
            .create_report(NewMessageReport {
                server_id: cmd.server_id,
                conversation_id: cmd.conversation_id,
                message_id: cmd.message_id,
                reporter_user_id: Some(cmd.actor.user_id),
                reason: reason.to_string(),
                franked: None,
            })
            .await
        {
            Ok(report) => report,
            Err(e) if matches!(e.kind(), RepoErrorKind::Conflict) => {
                return Err(ServiceError::Conflict(
                    "you already reported this message".to_string(),
                ));
            }
            Err(e) => return Err(e.into()),
        };
        info!(report_id = %report.id, message_id = %cmd.message_id, "message reported");

        self.audit(ModerationAuditEntry {
            actor: cmd.actor.user_id,
            server_id: cmd.server_id,
            command_id: audit_ids::REPORT_MESSAGE,
            args: serde_json::json!({
                "report_id": report.id.to_string(),
                "conversation_id": cmd.conversation_id.to_string(),
                "message_id": cmd.message_id.to_string(),
            }),
            dangerous: false,
            typed_verb: TypedVerb::Write,
        })
        .await;
        Ok(MessageReportDto::without_message(report))
    }

    async fn list_reports(
        &self,
        query: ListReportsQuery,
    ) -> ServiceResult<Page<MessageReportDto, ReportPageCursor>> {
        self.ensure_report_moderator(query.server_id, query.actor)
            .await?;
        let page = self
            .repos
            .moderation_repo
            .list_reports(
                query.server_id,
                query.status,
                query.limit.clamp(1, MAX_REPORT_PAGE_LIMIT),
                query.dir,
                query.cursor.map(Into::into),
            )
            .await?;
        let items = self
            .reports_with_messages(query.actor.user_id, page.items)
            .await?;
        Ok(Page::new(
            items,
            page.next.map(Into::into),
            page.prev.map(Into::into),
        ))
    }

    async fn resolve_report(&self, cmd: ResolveReportCmd) -> ServiceResult<MessageReportDto> {
        self.ensure_report_moderator(cmd.server_id, cmd.actor)
            .await?;
        let report = self
            .repos
            .moderation_repo
            .get_report(cmd.report_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        if report.server_id != cmd.server_id {
            return Err(ServiceError::NotFound);
        }
        let status: MessageReportStatus = cmd.outcome.into();
        let resolved = match self
            .repos
            .moderation_repo
            .resolve_report(report.id, status, cmd.actor.user_id, Utc::now())
            .await
        {
            Ok(r) => r,
            Err(e) if matches!(e.kind(), RepoErrorKind::PreconditionFailed) => {
                return Err(ServiceError::Conflict("report is not open".to_string()));
            }
            Err(e) => return Err(e.into()),
        };

        self.audit(ModerationAuditEntry {
            actor: cmd.actor.user_id,
            server_id: cmd.server_id,
            command_id: audit_ids::RESOLVE_REPORT,
            args: serde_json::json!({
                "report_id": cmd.report_id.to_string(),
                "outcome": status.as_str(),
            }),
            dangerous: false,
            typed_verb: TypedVerb::Write,
        })
        .await;

        let mut items = self
            .reports_with_messages(cmd.actor.user_id, vec![resolved])
            .await?;
        items.pop().ok_or(ServiceError::NotFound)
    }

    async fn get_report(&self, query: GetReportQuery) -> ServiceResult<MessageReportDto> {
        self.ensure_report_moderator(query.server_id, query.actor)
            .await?;
        let report = self
            .repos
            .moderation_repo
            .get_report(query.report_id)
            .await?
            .filter(|r| r.server_id == query.server_id)
            .ok_or(ServiceError::NotFound)?;
        let content = report.franked.as_ref().and_then(|f| f.content.clone());
        let (conversation_id, message_id) = (report.conversation_id, report.message_id);
        let mut dto = self
            .reports_with_messages(query.actor.user_id, vec![report])
            .await?
            .pop()
            .ok_or(ServiceError::NotFound)?;
        if content.is_some() {
            // Ids only: the content is never copied into the audit log.
            record_audit_action(
                self.audit_log_service.as_ref(),
                ModerationAuditEntry {
                    actor: query.actor.user_id,
                    server_id: query.server_id,
                    command_id: audit_ids::REPORT_VIEWED,
                    args: serde_json::json!({
                        "report_id": query.report_id.to_string(),
                        "conversation_id": conversation_id.to_string(),
                        "message_id": message_id.to_string(),
                    }),
                    dangerous: false,
                    typed_verb: TypedVerb::Read,
                },
                crate::e2ee::AUDIT_INITIATOR,
            )
            .await;
        }
        dto.franked_content = content;
        Ok(dto)
    }

    async fn authorize_report_attachment(
        &self,
        query: AuthorizeReportAttachmentQuery,
    ) -> ServiceResult<ReportAttachmentDto> {
        let not_found = |e: ServiceError| match e {
            ServiceError::PermissionDenied | ServiceError::Forbidden(_) => ServiceError::NotFound,
            e => e,
        };
        let report = self
            .moderated_report(Actor::new(query.actor_user_id), query.report_id)
            .await
            .map_err(not_found)?;
        let franked = report.franked.ok_or(ServiceError::NotFound)?;
        let stored = |a: &rim_core::message_attachment::model::MessageAttachment| {
            a.blob_sha256.as_deref() == Some(query.blob_sha256.as_slice())
                && !a.storage_url.starts_with("pending://")
        };
        let own = self
            .repos
            .message_attachment_repo
            .get_attachments_for_message(report.message_id)
            .await?
            .into_iter()
            .find(stored);
        let attachment = match own {
            Some(attachment) => Some(attachment),
            // A blob the verified content names, stored under another message (a forward
            // that reuses the blob, or an attachment row since removed from this message).
            None if franked
                .content
                .as_deref()
                .is_some_and(|c| content_blob_hashes(c).contains(&query.blob_sha256)) =>
            {
                self.repos
                    .message_attachment_repo
                    .find_stored_by_blob_sha256(report.server_id, query.blob_sha256.clone())
                    .await?
            }
            None => None,
        };
        let attachment = attachment.ok_or(ServiceError::NotFound)?;
        Ok(ReportAttachmentDto {
            storage_key: attachment.storage_url,
        })
    }

    async fn active_timeout(
        &self,
        server_id: ServerId,
        user_id: UserId,
    ) -> ServiceResult<Option<DateTime<Utc>>> {
        Ok(self
            .repos
            .moderation_repo
            .get_active_timeout(server_id, user_id, Utc::now())
            .await?
            .map(|t| t.until))
    }

    async fn clear_message_flag(&self, cmd: ClearMessageFlagCmd) -> ServiceResult<()> {
        // Role first: a non-moderator learns nothing about which ids exist.
        self.actor_moderator(cmd.server_id, cmd.actor.user_id)
            .await?;
        let conversation = ensure_conversation_in_server(
            self.repos.conversation_repo.as_ref(),
            cmd.conversation_id,
            cmd.server_id,
        )
        .await?;
        let message = self
            .repos
            .message_repo
            .get_by_id(cmd.message_id)
            .await?
            .ok_or(ServiceError::NotFound)?;
        if message.conversation_id != conversation.id {
            return Err(ServiceError::NotFound);
        }
        if !self
            .repos
            .message_repo
            .set_flagged_at(message.id, None)
            .await?
        {
            return Ok(());
        }
        info!(message_id = %message.id, "cleared a message's flag");

        self.audit(ModerationAuditEntry {
            actor: cmd.actor.user_id,
            server_id: cmd.server_id,
            command_id: audit_ids::CLEAR_MESSAGE_FLAG,
            args: serde_json::json!({
                "conversation_id": cmd.conversation_id.to_string(),
                "message_id": cmd.message_id.to_string(),
            }),
            dangerous: false,
            typed_verb: TypedVerb::Write,
        })
        .await;

        let dto = self.to_conversation_dto(conversation).await?;
        self.observers.emit(WorkspaceEvent::MessageFlagChanged {
            workspace_id: dto.server_id,
            conversation_id: dto.id,
            message_id: message.id,
            flagged: false,
            conversation_type: dto.conversation_type.as_str().to_string(),
            is_private: dto.is_private,
            member_user_ids: dto.member_ids,
        });
        Ok(())
    }

    async fn member_message_counts(
        &self,
        query: MemberMessageCountsQuery,
    ) -> ServiceResult<MemberMessageCountsDto> {
        self.authorize_bulk_target(query.server_id, query.actor.user_id, query.user_id)
            .await?;
        let counts = self
            .repos
            .message_repo
            .count_author_channel_messages(AuthorChannelScope {
                server_id: query.server_id,
                author: query.user_id,
                since: query.since,
                viewer: query.actor.user_id,
            })
            .await?;
        Ok(counts.into())
    }

    async fn delete_member_messages(
        &self,
        cmd: DeleteMemberMessagesCmd,
    ) -> ServiceResult<DeletedMemberMessagesDto> {
        let target = self
            .authorize_bulk_target(cmd.server_id, cmd.actor.user_id, cmd.user_id)
            .await?;
        let was_member = target.is_some();
        let scope = AuthorChannelScope {
            server_id: cmd.server_id,
            author: cmd.user_id,
            since: cmd.since,
            viewer: cmd.actor.user_id,
        };
        let ids = self
            .repos
            .message_repo
            .list_author_channels(scope, cmd.include_unjoined_private)
            .await?;
        let convs: HashMap<ConversationId, Conversation> = if ids.is_empty() {
            HashMap::new()
        } else {
            self.repos
                .conversation_repo
                .get_by_ids(&ids)
                .await?
                .into_iter()
                .map(|c| (c.id, c))
                .collect()
        };

        let mut progress = BulkProgress::default();
        let outcome = self
            .delete_in_batches(&cmd, &ids, &convs, &mut progress)
            .await;
        // Only a call that used its whole cap can have left matching messages behind.
        let recount = match &outcome {
            Ok(()) if progress.deleted >= u64::from(MAX_MEMBER_MESSAGES_PER_DELETE) => Some(
                self.repos
                    .message_repo
                    .count_author_channel_messages(scope)
                    .await,
            ),
            _ => None,
        };
        let has_more = match &recount {
            Some(Ok(left)) => {
                let unjoined = if cmd.include_unjoined_private {
                    left.unjoined_private.messages
                } else {
                    0
                };
                left.readable.messages + unjoined > 0
            }
            _ => false,
        };

        if progress.deleted > 0 {
            self.audit(ModerationAuditEntry {
                actor: cmd.actor.user_id,
                server_id: cmd.server_id,
                command_id: audit_ids::DELETE_MEMBER_MESSAGES,
                args: serde_json::json!({
                    "user_id": cmd.user_id.to_string(),
                    "since": cmd.since.map(|t| t.to_rfc3339()),
                    "include_unjoined_private": cmd.include_unjoined_private,
                    "deleted": progress.deleted,
                    "channels": progress.channels,
                    "has_more": has_more,
                    "was_member": was_member,
                    "complete": outcome.is_ok(),
                }),
                dangerous: true,
                typed_verb: TypedVerb::Delete,
            })
            .await;
        }
        info!(
            server_id = %cmd.server_id,
            user_id = %cmd.user_id,
            deleted = progress.deleted,
            "deleted a member's channel messages"
        );
        outcome?;
        if let Some(Err(e)) = recount {
            return Err(e.into());
        }
        Ok(DeletedMemberMessagesDto {
            deleted: progress.deleted,
            channels: progress.channels,
            has_more,
        })
    }
}
