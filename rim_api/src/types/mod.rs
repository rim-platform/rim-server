//! GraphQL object, input and enum types, split per domain to mirror the
//! resolver modules in `crate::query` and `crate::mutation`.
//!
//! Every type is re-exported here, so `crate::types::X` (and
//! `rim_api::types::X`) keeps working regardless of which file defines it.
//! Cursor inputs/outputs and the generic page types live in `pagination`.

pub(crate) mod account;
pub(crate) mod account_password;
pub(crate) mod attachment;
pub(crate) mod audit;
pub(crate) mod bot;
pub(crate) mod channel_lens;
pub(crate) mod command;
pub(crate) mod command_result;
pub(crate) mod conversation;
pub(crate) mod custom_emoji;
pub(crate) mod device_link;
pub(crate) mod dm_policy;
pub(crate) mod e2ee;
pub(crate) mod home_layout;
pub(crate) mod instance_moderation;
pub(crate) mod invite;
pub(crate) mod key_identity;
pub(crate) mod keybind;
pub(crate) mod macro_def;
pub(crate) mod message;
pub(crate) mod moderation;
pub(crate) mod notification;
pub(crate) mod pagination;
pub(crate) mod pipeline;
pub(crate) mod projects;
pub(crate) mod public_join_link;
pub(crate) mod relay;
pub(crate) mod remote_workspace;
pub(crate) mod server_info;
pub(crate) mod session_key;
pub(crate) mod thread;
pub(crate) mod user;
pub(crate) mod workspace;
pub(crate) mod workspace_plugin;
pub(crate) mod workspace_state;

pub use account::{AccountDeletionSchedule, RequestAccountDeletionInput};
pub use account_password::{
    PasswordChangeStart, PasswordChanged, PasswordLoginFinish, PasswordLoginStart,
    PasswordResetStart,
};
pub use attachment::{Attachment, AttachmentStatusEnum, UploadTicket};
pub use audit::{
    AuditLogEntry, AuditLogFilterInput, AuditLogPage, AuditLogPageInfo, AuditLogPaginationInput,
    AuditOutcomeGql, TypedVerbGql,
};
pub use bot::{
    Bot, BotInfo, BotToken, CreateBotInput, CreateIncomingWebhookInput, CreatedBot,
    CreatedBotToken, CreatedIncomingWebhook, IncomingWebhook, UpdateBotInput, WebhookFormatInfo,
    WebhookFormatPreview, WebhookHeader, WebhookPreset, WebhookPreviewOutcome,
    WebhookTestBodyState, WebhookTestDeliveries, WebhookTestDelivery, WebhookTestSession,
};
pub use channel_lens::{
    ChannelLens, FilterConditionGql, FilterConditionInput, FilterField, FilterLogic, FilterOp,
    FilterSpecGql, FilterSpecInput,
};
pub use command::{
    Command, CommandArgument, CommandArgumentType, CommandContextInput, CommandExecutionTarget,
    CommandInitiator, CommandSensitivity, CommandSourceKind, CommandSurface, UserCommand,
    UserCommandStep,
};
pub use command_result::{
    CommandResult, CommandResultStatus, ConfirmationChallenge, ConfirmationProofInput,
    InBandTokenInput, PipeStageResult,
};
pub use conversation::{
    ChannelListFilterInput, Conversation, ConversationMemberRemoval, ConversationTypeEnum,
    DirectReadReceipt, MutedConversation, PostingPolicyGql, UnreadCount,
};
pub use custom_emoji::CustomEmoji;
pub use device_link::{
    DeviceLink, DeviceLinkState, SealedMessage, SealedMessageInput, StartedDeviceLink,
};
pub use dm_policy::{
    DmFloorSource, DmFloorSourceKind, DmInbound, DmMembers, DmOutbound, DmOutside, DmOutsideFloor,
    MyDmSettings, WorkspaceDmPolicy, WorkspaceDmSetting,
};
pub use e2ee::{
    ClaimMlsKeyPackagesInput, ClaimedKeyPackage, EditEncryptedMessageInput, MessageEncryption,
    MlsCommit, MlsCommitPage, MlsDevice, MlsDeviceRefInput, MlsGroup, MlsKeyPackageStatus,
    MlsPendingDevice, MlsReaddRequest, MlsWelcome, MlsWelcomeCursorInput, PrincipalDevice,
    PrincipalDevices, ReportEncryptedMessageInput, RequestMlsReaddInput, SendEncryptedMessageInput,
    SubmitMlsCommitInput,
};
pub use home_layout::{HomeLayout, HomeLayoutSaved};
pub use instance_moderation::{
    InstanceAbuseReport, InstanceAccount, InstanceIpBlock, InstanceIpBlockOutcome,
    InstancePrincipalBlock, InstancePrincipalBlockOutcome, InstancePrincipalUnblockOutcome,
    InstanceProfileClearOutcome,
};
pub use invite::{
    InviteTokenPreviewGql, InviteTokenTypeGql, RegistrationModeGql, SignupWithKeyPayload,
    WorkspaceInvite, WorkspaceInviteCursorInput, WorkspaceInviteCursorOutput, WorkspaceInvitePage,
    WorkspaceInvitePreviewGql, WorkspaceInviteState,
};
pub use key_identity::{
    DeviceKey, KeyIdentity, KeyLogEntry, KeyLogEntryKind, KeyLoginChallenge, ProfileCard,
    RotateIdentityKeyInput, SignedStatement, SignedStatementInput, SignupWithKeyInput,
};
pub use keybind::{Keybind, KeybindContext, KeybindScope, KeybindSource};
pub use macro_def::{MacroDef, MacroStep};
pub use message::{
    ConversationChangesStatus, ConversationMessageChanges, LinkPreview, Message, MessageChange,
    MessageChangeCursorInput, MessageChangeKind, MessageChangesInput, MessagePostedVia,
    ReactionGroup, SearchMessagesInput, SearchResultMessage,
};
pub use moderation::{
    DeletedMemberMessages, MemberMessageCounts, MemberTimeout, MessageReport,
    MessageReportCursorInput, MessageReportCursorOutput, MessageReportPage, MessageReportStatus,
    MessageTally, ReportOutcome, ServerBan,
};
pub use notification::{
    ConversationNotificationLevel, DigestFrequency, DndWindow, DndWindowInput, Notification,
    NotificationCursorInput, NotificationCursorOutput, NotificationDueEvent, NotificationLevel,
    NotificationPage, NotificationReason, NotificationSettings, UpdateNotificationSettingsInput,
};
pub use pagination::{
    ChannelCursorInput, ChannelCursorOutput, ChannelPage, ConversationPage, InboxCursorInput,
    InboxCursorOutput, MessageCursorInput, MessageCursorOutput, MessagePage, PageInfo,
    SearchResultPage,
};
pub use pipeline::{
    CreatePipelineInput, PipelineActionGql, PipelineActionInput, PipelineFilterConditionGql,
    PipelineFilterConditionInput, PipelineFilterGql, PipelineFilterInput, PipelineGql,
    PipelineTriggerGql, PipelineTriggerInput, PipelineTriggerKindGql, UpdatePipelineInput,
};
pub use projects::{
    Project, ProjectInput, ProjectLink, ProjectLinkInput, ProjectsAnswer, SaveProjectAnswer,
};
pub use public_join_link::{
    JoinByPublicLinkOutcomeGql, JoinByPublicLinkPayload, JoinRequest, JoinRequestCursorInput,
    JoinRequestCursorOutput, JoinRequestPage, JoinRequestStatusGql, PublicJoinLink,
    PublicJoinLinkMode, PublicJoinLinkPreview, PublicJoinLinkViewer, UpdatePublicJoinLinkInput,
};
pub use relay::{
    BlockedPrincipal, Contact, ConversationPredecessor, DmRequest, DmRequestStatus,
    PredecessorInput, RelayInfo, RelayItem, RelayItemPage, RemoteIdentity, RemoteMemberInput,
    RemotePrincipalDevice, RemoteServer, StreamHead,
};
pub use remote_workspace::{
    JoinRemoteWorkspaceInput, RemoteJoinChallenge, RemoteJoinResult, RemoteSubscription,
    RevocationFanout, RevocationFanoutStatus,
};
pub use server_info::{
    API_VERSION, AuditRetention, InstancePolicy, ServerFeatureInfo, ServerFeatureState, ServerInfo,
    ServerLimits,
};
pub use session_key::ReloadSessionPayload;
pub use thread::Thread;
pub use user::{AvatarUrl, PresenceStatus, User, UserPresenceGql};
pub use workspace::{
    DeleteWorkspaceInput, DeleteWorkspacePayload, Server, ServerMember, ServerMemberRoleGql,
    TransferWorkspaceOwnershipInput,
};
pub use workspace_plugin::{
    AddWorkspacePluginInput, PluginRuntimeKind, PluginSignatureStatus, PluginSource,
    PluginSourceKind, UpdateWorkspacePluginInput, WorkspacePlugin, WorkspacePluginStatus,
};
pub use workspace_state::{
    DeleteWorkspaceStateInput, SetWorkspaceStateInput, WorkspaceStateEntryGql,
    WorkspaceStateScopeGql,
};
