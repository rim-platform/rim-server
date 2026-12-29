//! Through-the-stack e2e tests for the server-side notification rules.
//!
//! Every assertion goes through GraphQL: resolver → `NotificationService` / `MessageService` /
//! `ReadStateService` / `CommandService` → SeaORM repositories → Postgres. Notifications are
//! created synchronously after a message commits, so they are visible as soon as `sendMessage`
//! returns. The schema records every event, so `NotificationDue` is checked where it carries
//! more than the stored row (reactions); its `quiet` flag is covered by unit tests.
//!
//! Run with:
//! ```sh
//! cargo test -p rim_api --features e2e-tests -- --test-threads=1
//! ```
#![cfg(feature = "e2e-tests")]

mod support;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{Value, json};

use rim_api::AppSchema;
use rim_core::server_member::model::ServerMemberRole;
use rim_infra_db::sea_orm_impl::conversation::SeaOrmConversationRepository;
use rim_infra_db::sea_orm_impl::conversation_member::SeaOrmConversationMemberRepository;
use rim_infra_db::sea_orm_impl::message::SeaOrmMessageRepository;
use rim_infra_db::sea_orm_impl::notification::SeaOrmNotificationRepository;
use rim_infra_db::sea_orm_impl::server_member::SeaOrmServerMemberRepository;
use rim_infra_db::sea_orm_impl::user::SeaOrmUserRepository;
use rim_infra_services::email::{EmailMessage, EmailSender};
use rim_infra_services::notification::digest::DigestRunReport;
use rim_infra_services::notification::{
    DefaultNotificationJobs, NotificationJobRepos, NotificationJobs,
};
use rim_infra_services::presence::PresenceManager;
use rim_services::auth::dto::RegistrationMode;
use rim_services::events::{NoopBroadcaster, Observers, WorkspaceEvent};

use support::graphql::{
    Caller, anonymous_request, assert_each_refused, assert_each_refused_as, exec_err_code, exec_ok,
};
use support::roles::create_channel;
use support::roots::{CONVERSATION_NOTIFICATION_ROOTS, Targets};
use support::{RecordingBroadcaster, TestCtx, unknown_id};

const CREATE_CONVERSATION: &str = r#"
mutation Create($input: CreateConversationInput!) {
  conversation: createConversation(input: $input) { id }
}
"#;

const JOIN_CHANNEL: &str = r#"
mutation Join($serverId: ID!, $conversationId: ID!) {
  conversation: joinChannel(serverId: $serverId, conversationId: $conversationId) { id }
}
"#;

const ADD_MEMBERS: &str = r#"
mutation Add($serverId: ID!, $conversationId: ID!, $userIds: [ID!]!) {
  conversation: addConversationMembers(serverId: $serverId, conversationId: $conversationId,
                                       userIds: $userIds) { id }
}
"#;

const REMOVE_MEMBER: &str = r#"
mutation Remove($serverId: ID!, $conversationId: ID!, $userId: ID!) {
  removeConversationMember(serverId: $serverId, conversationId: $conversationId, userId: $userId)
}
"#;

const SEND_MESSAGE: &str = r#"
mutation Send($input: SendMessageInput!) { msg: sendMessage(input: $input) { id } }
"#;

const REPLY: &str = r#"
mutation Reply($input: ReplyToMessageInput!) { msg: replyToMessage(input: $input) { id } }
"#;

const DELETE_MESSAGE: &str = r#"
mutation Delete($input: DeleteMessageInput!) { deleteMessage(input: $input) }
"#;

const EDIT_MESSAGE: &str = r#"
mutation Edit($input: EditMessageInput!) { editMessage(input: $input) { id } }
"#;

const LEAVE_CONVERSATION: &str = r#"
mutation Leave($serverId: ID!, $conversationId: ID!) {
  leaveConversation(serverId: $serverId, conversationId: $conversationId)
}
"#;

const KICK: &str = r#"
mutation Kick($serverId: ID!, $userId: ID!) { kickMember(serverId: $serverId, userId: $userId) }
"#;

const MARK_AS_READ: &str = r#"
mutation MarkRead($input: MarkAsReadInput!) { markAsRead(input: $input) }
"#;

const MARK_ALL_AS_READ: &str = r#"
mutation MarkAllRead($workspaceId: ID!) { markAllAsRead(input: { workspaceId: $workspaceId }) }
"#;

const UNREAD_COUNTS: &str = r#"
query Unread($workspaceId: ID!) { unreadCounts(workspaceId: $workspaceId) { conversationId count } }
"#;

const UNREAD_AFTER: &str = r#"
query Unread($workspaceId: ID!) {
  unreadCounts(workspaceId: $workspaceId) { conversationId count unreadAfter }
}
"#;

const MARK_AS_UNREAD: &str = r#"
mutation MarkUnread($input: MarkAsUnreadInput!) { markAsUnread(input: $input) }
"#;

const DIRECT_READ_RECEIPT: &str = r#"
query Receipt($workspaceId: ID!, $conversationId: ID!) {
  receipt: directReadReceipt(workspaceId: $workspaceId, conversationId: $conversationId) {
    peerReadUpTo myReadUpTo
  }
}
"#;

const SEND_READ_RECEIPT: &str = r#"
mutation SendReceipt($input: SendReadReceiptInput!) { sendReadReceipt(input: $input) }
"#;

const SENT_AT: &str = r#"
query Sent($serverId: ID!, $conversationId: ID!, $messageId: ID!) {
  message(serverId: $serverId, conversationId: $conversationId, messageId: $messageId) { sentAt }
}
"#;

const MUTE: &str = r#"
mutation Mute($input: MuteConversationInput!) { muteConversation(input: $input) }
"#;

const UNMUTE: &str = r#"
mutation Unmute($input: UnmuteConversationInput!) { unmuteConversation(input: $input) }
"#;

const CONVERSATION_LEVEL: &str = r#"
query Conversation($serverId: ID!, $conversationId: ID!) {
  conversation(serverId: $serverId, conversationId: $conversationId) {
    id isMuted notificationLevel effectiveNotificationLevel
  }
}
"#;

const SET_LEVEL: &str = r#"
mutation SetLevel($serverId: ID!, $conversationId: ID!, $level: NotificationLevel) {
  level: setConversationNotificationLevel(serverId: $serverId, conversationId: $conversationId,
                                          level: $level) {
    conversationId level effectiveLevel mutedUntil
  }
}
"#;

const SETTINGS: &str = r#"
query Settings($serverId: ID!) {
  settings: myNotificationSettings(serverId: $serverId) {
    serverId defaultLevel keywords dnd { start end timezone } dndPaused dndPausedUntil digest
    reactions
  }
}
"#;

const UPDATE_SETTINGS: &str = r#"
mutation Update($serverId: ID!, $input: UpdateNotificationSettingsInput!) {
  settings: updateNotificationSettings(serverId: $serverId, input: $input) {
    serverId defaultLevel keywords dnd { start end timezone } dndPaused dndPausedUntil digest
    reactions
  }
}
"#;

const SET_DND: &str = r#"
mutation Dnd($serverId: ID!, $paused: Boolean!, $until: DateTime) {
  settings: setDoNotDisturb(serverId: $serverId, paused: $paused, until: $until) {
    dndPaused dndPausedUntil
  }
}
"#;

const NOTIFICATIONS: &str = r#"
query Notifications($serverId: ID!, $unreadOnly: Boolean, $dir: PageDir,
                    $cursor: NotificationCursorInput, $limit: Int) {
  page: myNotifications(serverId: $serverId, unreadOnly: $unreadOnly, dir: $dir,
                        cursor: $cursor, limit: $limit) {
    items {
      id conversationId messageId reason createdAt readAt
      conversation { id title }
      message { id text author { username } }
      reactionEmoji reactedBy { id username }
    }
    next { createdAt notificationId }
    prev { createdAt notificationId }
    pageInfo { hasNext hasPrev }
  }
}
"#;

const UNREAD_COUNT: &str = r#"
query Count($serverId: ID!) { count: myUnreadNotificationCount(serverId: $serverId) }
"#;

const MARK_NOTIFICATIONS_READ: &str = r#"
mutation MarkNotificationsRead($serverId: ID!, $ids: [ID!], $allBefore: DateTime) {
  changed: markNotificationsRead(serverId: $serverId, ids: $ids, allBefore: $allBefore)
}
"#;

const TOGGLE_REACTION: &str = r#"
mutation React($input: ToggleReactionInput!) { toggleReaction(input: $input) { emoji } }
"#;

const EXECUTE: &str = r#"
mutation Exec($commandId: String!, $args: JSON, $context: CommandContextInput) {
  result: executeCommand(input: { commandId: $commandId, args: $args, commandContext: $context }) {
    status message payload
  }
}
"#;

struct Fixture {
    ctx: TestCtx,
    schema: AppSchema,
    /// Every event the services emitted.
    events: Arc<RecordingBroadcaster>,
    server_id: String,
    /// Workspace owner.
    alice: Caller,
    bob: Caller,
    carol: Caller,
    /// A public channel created by alice that bob and carol joined.
    general: String,
}

async fn setup() -> Fixture {
    let ctx = TestCtx::new().await;
    let server = ctx.create_server("notifications-e2e").await;
    let alice_user = ctx.create_user("nt-alice").await;
    let bob_user = ctx.create_user("nt-bob").await;
    let carol_user = ctx.create_user("nt-carol").await;
    ctx.add_owner(&server, &alice_user).await;
    ctx.add_member(&server, &bob_user, ServerMemberRole::Member)
        .await;
    ctx.add_member(&server, &carol_user, ServerMemberRole::Member)
        .await;
    let (schema, _provider, events) = ctx.build_recording(RegistrationMode::InviteOnly);
    let mut f = Fixture {
        alice: ctx.caller(&alice_user).await,
        bob: ctx.caller(&bob_user).await,
        carol: ctx.caller(&carol_user).await,
        server_id: server.id.to_string(),
        schema,
        events,
        ctx,
        general: String::new(),
    };
    let alice = f.alice;
    f.general = create_channel(&f.schema, &alice, &f.server_id, "general", false).await;
    let (bob, carol, general) = (f.bob, f.carol, f.general.clone());
    f.join(&bob, &general).await;
    f.join(&carol, &general).await;
    f
}

fn mention(who: &Caller) -> String {
    format!("<@{}>", who.user_id)
}

impl Fixture {
    fn ids(&self, conversation_id: &str) -> Value {
        json!({ "serverId": self.server_id, "conversationId": conversation_id })
    }

    async fn create_dm(&self, who: &Caller, other: &Caller) -> String {
        let data = exec_ok(
            &self.schema,
            who.request(
                CREATE_CONVERSATION,
                json!({ "input": {
                    "serverId": self.server_id, "otherUserId": other.user_id.to_string(),
                } }),
            ),
        )
        .await;
        data["conversation"]["id"].as_str().expect("id").to_string()
    }

    async fn join(&self, who: &Caller, conversation_id: &str) {
        exec_ok(
            &self.schema,
            who.request(JOIN_CHANNEL, self.ids(conversation_id)),
        )
        .await;
    }

    async fn send(&self, who: &Caller, conversation_id: &str, text: &str) -> String {
        let data = exec_ok(
            &self.schema,
            who.request(
                SEND_MESSAGE,
                json!({ "input": {
                    "serverId": self.server_id, "conversationId": conversation_id, "text": text,
                } }),
            ),
        )
        .await;
        data["msg"]["id"].as_str().expect("id").to_string()
    }

    async fn react(&self, who: &Caller, conversation_id: &str, message_id: &str, emoji: &str) {
        exec_ok(
            &self.schema,
            who.request(
                TOGGLE_REACTION,
                json!({ "input": {
                    "serverId": self.server_id, "conversationId": conversation_id,
                    "messageId": message_id, "emoji": emoji,
                } }),
            ),
        )
        .await;
    }

    /// `(recipient, reason, reaction_emoji, reaction_by)` of every `NotificationDue` emitted so
    /// far, in order.
    fn notification_events(&self) -> Vec<(String, String, Option<String>, Option<String>)> {
        self.events
            .events()
            .into_iter()
            .filter_map(|event| match event {
                WorkspaceEvent::NotificationDue {
                    user_id,
                    reason,
                    reaction_emoji,
                    reaction_by,
                    ..
                } => Some((
                    user_id.to_string(),
                    reason,
                    reaction_emoji,
                    reaction_by.map(|by| by.to_string()),
                )),
                _ => None,
            })
            .collect()
    }

    async fn notifications_page(&self, who: &Caller, vars: Value) -> Value {
        let mut vars = vars;
        vars["serverId"] = json!(self.server_id);
        exec_ok(&self.schema, who.request(NOTIFICATIONS, vars)).await["page"].clone()
    }

    /// All of `who`'s notifications, newest first.
    async fn notifications(&self, who: &Caller) -> Vec<Value> {
        self.notifications_page(who, json!({ "limit": 100 })).await["items"]
            .as_array()
            .expect("items")
            .clone()
    }

    /// `(messageId, reason)` of `who`'s notifications, newest first.
    async fn reasons(&self, who: &Caller) -> Vec<(String, String)> {
        self.notifications(who)
            .await
            .iter()
            .map(|n| {
                (
                    n["messageId"].as_str().expect("messageId").to_string(),
                    n["reason"].as_str().expect("reason").to_string(),
                )
            })
            .collect()
    }

    async fn unread_count(&self, who: &Caller) -> i64 {
        exec_ok(
            &self.schema,
            who.request(UNREAD_COUNT, json!({ "serverId": self.server_id })),
        )
        .await["count"]
            .as_i64()
            .expect("count")
    }

    async fn set_level(&self, who: &Caller, conversation_id: &str, level: Value) -> Value {
        let mut vars = self.ids(conversation_id);
        vars["level"] = level;
        exec_ok(&self.schema, who.request(SET_LEVEL, vars)).await["level"].clone()
    }

    async fn update_settings(&self, who: &Caller, input: Value) -> Value {
        exec_ok(
            &self.schema,
            who.request(
                UPDATE_SETTINGS,
                json!({ "serverId": self.server_id, "input": input }),
            ),
        )
        .await["settings"]
            .clone()
    }

    async fn update_settings_err(&self, who: &Caller, input: Value) -> String {
        exec_err_code(
            &self.schema,
            who.request(
                UPDATE_SETTINGS,
                json!({ "serverId": self.server_id, "input": input }),
            ),
        )
        .await
    }

    async fn conversation_level(&self, who: &Caller, conversation_id: &str) -> Value {
        exec_ok(
            &self.schema,
            who.request(CONVERSATION_LEVEL, self.ids(conversation_id)),
        )
        .await["conversation"]
            .clone()
    }

    async fn mark_read(
        &self,
        who: &Caller,
        ids: Option<Vec<String>>,
        all_before: Option<String>,
    ) -> i64 {
        exec_ok(
            &self.schema,
            who.request(
                MARK_NOTIFICATIONS_READ,
                json!({ "serverId": self.server_id, "ids": ids, "allBefore": all_before }),
            ),
        )
        .await["changed"]
            .as_i64()
            .expect("changed")
    }

    async fn execute(
        &self,
        who: &Caller,
        command_id: &str,
        args: Value,
        conversation: Option<&str>,
    ) -> Value {
        exec_ok(
            &self.schema,
            who.request(
                EXECUTE,
                json!({
                    "commandId": command_id,
                    "args": args,
                    "context": { "workspaceId": self.server_id, "conversationId": conversation },
                }),
            ),
        )
        .await["result"]
            .clone()
    }
}

/// Collects the emails the digest job sends.
#[derive(Default)]
struct Outbox(Mutex<Vec<EmailMessage>>);

#[async_trait]
impl EmailSender for Outbox {
    async fn send(&self, message: EmailMessage) -> anyhow::Result<()> {
        self.0.lock().expect("lock").push(message);
        Ok(())
    }
}

impl Fixture {
    /// Make every stored notification two hours old, past the hourly digest interval.
    async fn age_notifications(&self) {
        self.ctx
            .conn
            .execute_unprepared(
                "UPDATE user_notification SET created_at = now() - interval '2 hours'",
            )
            .await
            .expect("age notifications");
    }

    /// Every stored notification of `who`, in any workspace, read or not.
    async fn stored_notifications(&self, who: &Caller) -> i64 {
        let row = self
            .ctx
            .conn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT count(*) AS n FROM user_notification WHERE user_id = $1",
                [uuid::Uuid::from(who.user_id).into()],
            ))
            .await
            .expect("count")
            .expect("row");
        row.try_get("", "n").expect("n")
    }

    /// Run the digest job over the real repositories and return what it sent.
    async fn run_digest(&self) -> (DigestRunReport, Vec<EmailMessage>) {
        let db = &self.ctx.db;
        let outbox = Arc::new(Outbox::default());
        let observers = Observers::new(Arc::new(NoopBroadcaster));
        let jobs = DefaultNotificationJobs::new(
            NotificationJobRepos {
                notification_repo: Arc::new(SeaOrmNotificationRepository::new(db.clone())),
                message_repo: Arc::new(SeaOrmMessageRepository::new(db.clone())),
                conversation_repo: Arc::new(SeaOrmConversationRepository::new(db.clone())),
                user_repo: Arc::new(SeaOrmUserRepository::new(db.clone())),
                server_member_repo: Arc::new(SeaOrmServerMemberRepository::new(db.clone())),
                conversation_member_repo: Arc::new(SeaOrmConversationMemberRepository::new(
                    db.clone(),
                )),
            },
            Arc::clone(&outbox) as Arc<dyn EmailSender>,
            Arc::new(PresenceManager::new(Arc::new(observers))),
            None,
        );
        let report = jobs.run_digest(chrono::Utc::now()).await.expect("digest");
        let sent = outbox.0.lock().expect("lock").clone();
        (report, sent)
    }
}

/// Settings `input` with defaults for the fields a test does not care about.
fn settings_input(default_level: &str, keywords: &[&str], digest: &str) -> Value {
    json!({ "defaultLevel": default_level, "keywords": keywords, "dnd": null, "digest": digest })
}

/// Alice sets `MENTIONS` on #general: bob's plain message creates nothing for her, his `@alice`
/// does. Carol, on the default `ALL`, is told about both.
#[tokio::test]
async fn mentions_level_admits_mentions_only() {
    let f = setup().await;
    let level = f.set_level(&f.alice, &f.general, json!("MENTIONS")).await;
    assert_eq!(level["level"], "MENTIONS");
    assert_eq!(level["effectiveLevel"], "MENTIONS");
    let conv = f.conversation_level(&f.alice, &f.general).await;
    assert_eq!(conv["notificationLevel"], "MENTIONS");
    assert_eq!(conv["effectiveNotificationLevel"], "MENTIONS");
    assert_eq!(conv["isMuted"], false);
    let carol_view = f.conversation_level(&f.carol, &f.general).await;
    assert_eq!(carol_view["notificationLevel"], Value::Null);
    assert_eq!(carol_view["effectiveNotificationLevel"], "ALL");

    let plain = f.send(&f.bob, &f.general, "hello everyone").await;
    assert!(f.reasons(&f.alice).await.is_empty());

    let ping = f
        .send(
            &f.bob,
            &f.general,
            &format!("{} can you look?", mention(&f.alice)),
        )
        .await;
    assert_eq!(
        f.reasons(&f.alice).await,
        vec![(ping.clone(), "MENTION".to_string())]
    );
    assert_eq!(
        f.reasons(&f.carol).await,
        vec![(ping, "ALL".to_string()), (plain, "ALL".to_string())]
    );
    // The author is never notified about their own message.
    assert!(f.reasons(&f.bob).await.is_empty());

    // `level: null` goes back to the workspace default.
    let level = f.set_level(&f.alice, &f.general, Value::Null).await;
    assert_eq!(level["level"], Value::Null);
    assert_eq!(level["effectiveLevel"], "ALL");
}

#[tokio::test]
async fn channel_mention_and_keyword_hits_pass_the_mentions_level() {
    let f = setup().await;
    let saved = f
        .update_settings(
            &f.carol,
            settings_input("MENTIONS", &[" Deploy ", "on-call"], "OFF"),
        )
        .await;
    assert_eq!(saved["defaultLevel"], "MENTIONS");
    assert_eq!(saved["keywords"], json!(["deploy", "on-call"]));

    let hit = f
        .send(&f.bob, &f.general, "Deploy finished, all green")
        .await;
    f.send(&f.bob, &f.general, "deployment notes are in the doc")
        .await;
    let everyone = f.send(&f.bob, &f.general, "@channel standup in 5").await;
    assert_eq!(
        f.reasons(&f.carol).await,
        vec![
            (everyone, "MENTION".to_string()),
            (hit, "KEYWORD".to_string())
        ]
    );
}

#[tokio::test]
async fn direct_messages_are_direct_even_under_mentions() {
    let f = setup().await;
    f.update_settings(&f.alice, settings_input("MENTIONS", &[], "OFF"))
        .await;
    let dm = f.create_dm(&f.bob, &f.alice).await;
    let msg = f.send(&f.bob, &dm, "quick question").await;
    assert_eq!(f.reasons(&f.alice).await, vec![(msg, "DIRECT".to_string())]);
}

#[tokio::test]
async fn none_level_and_mutes_yield_nothing() {
    let f = setup().await;
    f.set_level(&f.alice, &f.general, json!("NONE")).await;
    f.send(&f.bob, &f.general, &format!("{} urgent", mention(&f.alice)))
        .await;
    f.send(&f.bob, &f.general, "@here anyone?").await;
    assert!(f.reasons(&f.alice).await.is_empty(), "NONE means none");
    let conv = f.conversation_level(&f.alice, &f.general).await;
    assert_eq!(conv["isMuted"], true, "an explicit NONE reads as muted");

    // muteConversation / unmuteConversation keep their shape and interplay with the level.
    let unmuted = exec_ok(
        &f.schema,
        f.alice
            .request(UNMUTE, json!({ "input": f.ids(&f.general) })),
    )
    .await;
    assert_eq!(unmuted["unmuteConversation"], true);
    let conv = f.conversation_level(&f.alice, &f.general).await;
    assert_eq!(conv["notificationLevel"], Value::Null);
    assert_eq!(conv["isMuted"], false);

    let input = json!({
        "serverId": f.server_id, "conversationId": f.general,
        "mutedUntil": (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339(),
    });
    let muted = exec_ok(&f.schema, f.alice.request(MUTE, json!({ "input": input }))).await;
    assert_eq!(muted["muteConversation"], true);
    let conv = f.conversation_level(&f.alice, &f.general).await;
    assert_eq!(conv["isMuted"], true);
    assert_eq!(conv["effectiveNotificationLevel"], "NONE");
    f.send(
        &f.bob,
        &f.general,
        &format!("{} still there?", mention(&f.alice)),
    )
    .await;
    assert!(
        f.reasons(&f.alice).await.is_empty(),
        "a timed mute silences"
    );

    exec_ok(
        &f.schema,
        f.alice
            .request(UNMUTE, json!({ "input": f.ids(&f.general) })),
    )
    .await;
    let back = f.send(&f.bob, &f.general, "welcome back").await;
    assert_eq!(f.reasons(&f.alice).await, vec![(back, "ALL".to_string())]);
}

/// Inside the do-not-disturb window (or pause) the notification is still stored; the `quiet`
/// flag on the realtime event is unit-tested.
#[tokio::test]
async fn dnd_still_records_notifications() {
    let f = setup().await;
    let now = chrono::Utc::now();
    let start = (now - chrono::Duration::hours(1))
        .format("%H:%M")
        .to_string();
    let end = (now + chrono::Duration::hours(1))
        .format("%H:%M")
        .to_string();
    let saved = f
        .update_settings(
            &f.alice,
            json!({
                "defaultLevel": "ALL", "keywords": [], "digest": "HOURLY",
                "dnd": { "start": start, "end": end, "timezone": "UTC" },
            }),
        )
        .await;
    assert_eq!(
        saved["dnd"],
        json!({ "start": start, "end": end, "timezone": "UTC" })
    );
    assert_eq!(saved["digest"], "HOURLY");
    let msg = f.send(&f.bob, &f.general, "late night thought").await;
    assert_eq!(f.reasons(&f.alice).await, vec![(msg, "ALL".to_string())]);

    // The manual pause is separate from the window and survives a settings save.
    let paused = exec_ok(
        &f.schema,
        f.alice.request(
            SET_DND,
            json!({ "serverId": f.server_id, "paused": true, "until": null }),
        ),
    )
    .await["settings"]
        .clone();
    assert_eq!(paused["dndPaused"], true);
    assert_eq!(paused["dndPausedUntil"], Value::Null);
    f.update_settings(&f.alice, settings_input("ALL", &[], "OFF"))
        .await;
    let settings = exec_ok(
        &f.schema,
        f.alice
            .request(SETTINGS, json!({ "serverId": f.server_id })),
    )
    .await["settings"]
        .clone();
    assert_eq!(settings["dndPaused"], true);
    assert_eq!(settings["dnd"], Value::Null);
    let quiet = f.send(&f.bob, &f.general, "while paused").await;
    assert_eq!(f.reasons(&f.alice).await[0], (quiet, "ALL".to_string()));

    // `until` in the past is refused; `until` without `paused` too.
    let past = (chrono::Utc::now() - chrono::Duration::minutes(5)).to_rfc3339();
    let code = exec_err_code(
        &f.schema,
        f.alice.request(
            SET_DND,
            json!({ "serverId": f.server_id, "paused": true, "until": past }),
        ),
    )
    .await;
    assert_eq!(code, "VALIDATION");
    let code = exec_err_code(
        &f.schema,
        f.alice.request(
            SET_DND,
            json!({ "serverId": f.server_id, "paused": false, "until": past }),
        ),
    )
    .await;
    assert_eq!(code, "VALIDATION");
}

#[tokio::test]
async fn settings_defaults_and_validation() {
    let f = setup().await;
    let settings = exec_ok(
        &f.schema,
        f.carol
            .request(SETTINGS, json!({ "serverId": f.server_id })),
    )
    .await["settings"]
        .clone();
    assert_eq!(
        settings,
        json!({
            "serverId": f.server_id, "defaultLevel": "ALL", "keywords": [], "dnd": null,
            "dndPaused": false, "dndPausedUntil": null, "digest": "OFF", "reactions": true,
        })
    );

    assert_eq!(
        f.update_settings_err(&f.carol, settings_input("ALL", &["x"], "OFF"))
            .await,
        "VALIDATION"
    );
    let too_many: Vec<String> = (0..21).map(|i| format!("word{i}")).collect();
    let too_many: Vec<&str> = too_many.iter().map(String::as_str).collect();
    assert_eq!(
        f.update_settings_err(&f.carol, settings_input("ALL", &too_many, "OFF"))
            .await,
        "VALIDATION"
    );
    for dnd in [
        json!({ "start": "22:00", "end": "07:00", "timezone": "Mars/Base" }),
        json!({ "start": "25:00", "end": "07:00", "timezone": "UTC" }),
        json!({ "start": "08:00", "end": "08:00", "timezone": "UTC" }),
    ] {
        let code = f
            .update_settings_err(
                &f.carol,
                json!({ "defaultLevel": "ALL", "keywords": [], "digest": "OFF", "dnd": dnd }),
            )
            .await;
        assert_eq!(code, "VALIDATION", "{dnd}");
    }
}

#[tokio::test]
async fn notifications_page_and_mark_read() {
    let f = setup().await;
    let mut sent = vec![];
    for i in 0..5 {
        sent.push(f.send(&f.bob, &f.general, &format!("message {i}")).await);
    }
    assert_eq!(f.unread_count(&f.alice).await, 5);

    // Newest first, two at a time.
    let mut seen = vec![];
    let mut cursor = Value::Null;
    loop {
        let page = f
            .notifications_page(
                &f.alice,
                json!({ "limit": 2, "dir": "AFTER", "cursor": cursor }),
            )
            .await;
        for item in page["items"].as_array().expect("items") {
            seen.push(item["messageId"].as_str().expect("id").to_string());
            assert_eq!(item["conversation"]["title"], "general");
            assert_eq!(item["message"]["author"]["username"], "nt-bob");
            assert!(item["readAt"].is_null());
        }
        if page["next"].is_null() {
            assert_eq!(page["pageInfo"]["hasNext"], false);
            break;
        }
        assert_eq!(page["pageInfo"]["hasNext"], true);
        cursor = page["next"].clone();
    }
    let mut newest_first = sent.clone();
    newest_first.reverse();
    assert_eq!(seen, newest_first);

    // Mark the newest read by id: the unread filter and count follow.
    let items = f.notifications(&f.alice).await;
    let newest = items[0]["id"].as_str().expect("id").to_string();
    assert_eq!(
        f.mark_read(&f.alice, Some(vec![newest.clone()]), None)
            .await,
        1
    );
    assert_eq!(f.mark_read(&f.alice, Some(vec![newest]), None).await, 0);
    assert_eq!(f.unread_count(&f.alice).await, 4);
    let unread = f
        .notifications_page(&f.alice, json!({ "unreadOnly": true, "limit": 50 }))
        .await;
    assert_eq!(unread["items"].as_array().expect("items").len(), 4);

    // Someone else's notification id is ignored.
    let carol_items = f.notifications(&f.carol).await;
    let carols = carol_items[0]["id"].as_str().expect("id").to_string();
    assert_eq!(f.mark_read(&f.alice, Some(vec![carols]), None).await, 0);
    assert_eq!(f.unread_count(&f.carol).await, 5);

    // All before now.
    let now = chrono::Utc::now().to_rfc3339();
    assert_eq!(f.mark_read(&f.alice, None, Some(now)).await, 4);
    assert_eq!(f.unread_count(&f.alice).await, 0);

    // Exactly one of `ids` / `allBefore`.
    for vars in [
        json!({ "serverId": f.server_id }),
        json!({ "serverId": f.server_id, "ids": [], "allBefore": chrono::Utc::now().to_rfc3339() }),
    ] {
        let code = exec_err_code(&f.schema, f.alice.request(MARK_NOTIFICATIONS_READ, vars)).await;
        assert_eq!(code, "VALIDATION");
    }
}

#[tokio::test]
async fn reading_the_conversation_clears_its_notifications() {
    let f = setup().await;
    let other = create_channel(&f.schema, &f.alice, &f.server_id, "random", false).await;
    f.join(&f.bob, &other).await;
    f.send(&f.bob, &f.general, "one").await;
    f.send(&f.bob, &f.general, "two").await;
    f.send(&f.bob, &other, "elsewhere").await;
    assert_eq!(f.unread_count(&f.alice).await, 3);

    exec_ok(
        &f.schema,
        f.alice.request(
            MARK_AS_READ,
            json!({ "input": {
                "workspaceId": f.server_id, "conversationId": f.general,
                "readAt": chrono::Utc::now().to_rfc3339(),
            } }),
        ),
    )
    .await;
    assert_eq!(
        f.unread_count(&f.alice).await,
        1,
        "only #random stays unread"
    );

    // markAllAsRead reads every joined conversation and the rest of the notifications.
    let workspace = json!({ "workspaceId": f.server_id });
    let unread = || async {
        let data = exec_ok(&f.schema, f.alice.request(UNREAD_COUNTS, workspace.clone())).await;
        let counts = data["unreadCounts"].as_array().expect("counts").clone();
        counts
            .into_iter()
            .filter(|c| c["count"] != 0)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        unread().await,
        [json!({ "conversationId": other, "count": 1 })]
    );
    let data = exec_ok(
        &f.schema,
        f.alice.request(MARK_ALL_AS_READ, workspace.clone()),
    )
    .await;
    assert_eq!(data["markAllAsRead"], true);
    assert_eq!(unread().await, Vec::<Value>::new());
    assert_eq!(f.unread_count(&f.alice).await, 0);
}

/// A private channel never notifies a workspace member outside it, not even for `@channel`
/// or a direct `<@user>` mention.
#[tokio::test]
async fn private_channel_never_notifies_non_members() {
    let f = setup().await;
    let secret = create_channel(&f.schema, &f.alice, &f.server_id, "secret", true).await;
    exec_ok(
        &f.schema,
        f.alice.request(
            ADD_MEMBERS,
            json!({
                "serverId": f.server_id, "conversationId": secret,
                "userIds": [f.bob.user_id.to_string()],
            }),
        ),
    )
    .await;
    let msg = f
        .send(
            &f.bob,
            &secret,
            &format!(
                "@channel and {} and {}",
                mention(&f.carol),
                mention(&f.alice)
            ),
        )
        .await;
    assert!(f.reasons(&f.carol).await.is_empty());
    assert_eq!(
        f.reasons(&f.alice).await,
        vec![(msg, "MENTION".to_string())]
    );

    // Once removed, the channel's notifications leave the inbox; the others stay.
    let in_general = f.send(&f.alice, &f.general, "for everyone").await;
    let earlier = f.send(&f.alice, &secret, "for bob").await;
    let bob_items = f.notifications(&f.bob).await;
    assert_eq!(bob_items[0]["messageId"], json!(earlier));
    assert_eq!(bob_items[0]["message"]["text"], "for bob");
    exec_ok(
        &f.schema,
        f.alice.request(
            REMOVE_MEMBER,
            json!({
                "serverId": f.server_id, "conversationId": secret,
                "userId": f.bob.user_id.to_string(),
            }),
        ),
    )
    .await;
    assert_eq!(
        f.reasons(&f.bob).await,
        vec![(in_general, "ALL".to_string())]
    );
    assert_eq!(f.unread_count(&f.bob).await, 1);
}

#[tokio::test]
async fn leaving_a_conversation_drops_only_its_notifications() {
    let f = setup().await;
    let secret = create_channel(&f.schema, &f.alice, &f.server_id, "secret", true).await;
    exec_ok(
        &f.schema,
        f.alice.request(
            ADD_MEMBERS,
            json!({
                "serverId": f.server_id, "conversationId": secret,
                "userIds": [f.bob.user_id.to_string()],
            }),
        ),
    )
    .await;
    let in_general = f.send(&f.alice, &f.general, "for everyone").await;
    f.send(&f.alice, &secret, "for bob").await;
    assert_eq!(f.unread_count(&f.bob).await, 2);

    exec_ok(&f.schema, f.bob.request(LEAVE_CONVERSATION, f.ids(&secret))).await;
    assert_eq!(
        f.reasons(&f.bob).await,
        vec![(in_general, "ALL".to_string())]
    );
    assert_eq!(f.unread_count(&f.bob).await, 1);
}

/// A kicked member's pending notifications go with them: an edit made after the kick never
/// reaches them by email, while other members still get their digest.
#[tokio::test]
async fn kicked_member_gets_no_digest_of_a_later_edit() {
    let f = setup().await;
    let secret = create_channel(&f.schema, &f.alice, &f.server_id, "secret", true).await;
    exec_ok(
        &f.schema,
        f.alice.request(
            ADD_MEMBERS,
            json!({
                "serverId": f.server_id, "conversationId": secret,
                "userIds": [f.bob.user_id.to_string()],
            }),
        ),
    )
    .await;
    for who in [&f.bob, &f.carol] {
        f.update_settings(who, settings_input("ALL", &[], "HOURLY"))
            .await;
    }
    let before = f.send(&f.alice, &secret, "before removal").await;
    f.send(&f.alice, &f.general, "general news").await;
    f.age_notifications().await;

    exec_ok(
        &f.schema,
        f.alice.request(
            KICK,
            json!({ "serverId": f.server_id, "userId": f.bob.user_id.to_string() }),
        ),
    )
    .await;
    assert_eq!(f.stored_notifications(&f.bob).await, 0);
    exec_ok(
        &f.schema,
        f.alice.request(
            EDIT_MESSAGE,
            json!({ "input": {
                "serverId": f.server_id, "conversationId": secret, "messageId": before,
                "text": "SECRET ADDED AFTER REMOVAL",
            } }),
        ),
    )
    .await;

    let (report, sent) = f.run_digest().await;
    assert_eq!((report.candidates, report.sent), (1, 1));
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "nt-carol@test.example.com");
    assert!(sent[0].body_text.contains("general news"));
    assert!(sent.iter().all(|m| !m.body_text.contains("SECRET")));
}

#[tokio::test]
async fn thread_replies_reach_participants_under_mentions() {
    let f = setup().await;
    f.set_level(&f.alice, &f.general, json!("MENTIONS")).await;
    f.set_level(&f.carol, &f.general, json!("MENTIONS")).await;
    let root = f.send(&f.alice, &f.general, "proposal: move standup").await;
    let reply = exec_ok(
        &f.schema,
        f.bob.request(
            REPLY,
            json!({ "input": {
                "serverId": f.server_id, "conversationId": f.general,
                "rootMessageId": root, "text": "fine by me",
            } }),
        ),
    )
    .await["msg"]["id"]
        .as_str()
        .expect("id")
        .to_string();
    assert_eq!(
        f.reasons(&f.alice).await,
        vec![(reply.clone(), "THREAD_REPLY".to_string())]
    );
    assert!(
        f.reasons(&f.carol).await.is_empty(),
        "carol never took part"
    );
    let alice_items = f.notifications(&f.alice).await;
    assert_eq!(alice_items[0]["message"]["text"], "fine by me");
}

#[tokio::test]
async fn deleting_a_message_drops_its_unread_notifications() {
    let f = setup().await;
    let msg = f.send(&f.bob, &f.general, "oops, wrong channel").await;
    let keep = f.send(&f.bob, &f.general, "this one stays").await;
    let alice_items = f.notifications(&f.alice).await;
    let alice_keep = alice_items
        .iter()
        .find(|n| n["messageId"] == json!(keep))
        .expect("kept")["id"]
        .as_str()
        .expect("id")
        .to_string();
    // Carol read hers first: a read notification survives the delete.
    let carol_items = f.notifications(&f.carol).await;
    let carol_msg = carol_items
        .iter()
        .find(|n| n["messageId"] == json!(msg))
        .expect("carol's")["id"]
        .as_str()
        .expect("id")
        .to_string();
    f.mark_read(&f.carol, Some(vec![carol_msg]), None).await;

    exec_ok(
        &f.schema,
        f.bob.request(
            DELETE_MESSAGE,
            json!({ "input": {
                "serverId": f.server_id, "conversationId": f.general, "messageId": msg,
            } }),
        ),
    )
    .await;
    assert_eq!(
        f.reasons(&f.alice).await,
        vec![(keep.clone(), "ALL".to_string())]
    );
    assert_eq!(f.notifications(&f.alice).await[0]["id"], json!(alice_keep));
    assert_eq!(f.reasons(&f.carol).await.len(), 2, "the read row stays");
}

/// The three builtins run through `executeCommand` with no capability grant.
#[tokio::test]
async fn notification_commands_dispatch_to_the_service() {
    let f = setup().await;
    let result = f
        .execute(
            &f.alice,
            "notifications.set_level",
            json!({ "level": "none" }),
            Some(&f.general),
        )
        .await;
    assert_eq!(result["status"], "SUCCESS", "{result}");
    assert_eq!(result["payload"]["effective_level"], "none");
    let conv = f.conversation_level(&f.alice, &f.general).await;
    assert_eq!(conv["notificationLevel"], "NONE");

    let result = f
        .execute(
            &f.alice,
            "notifications.dnd",
            json!({ "mode": "until", "minutes": 30 }),
            None,
        )
        .await;
    assert_eq!(result["status"], "SUCCESS", "{result}");
    assert_eq!(result["payload"]["paused"], true);
    let settings = exec_ok(
        &f.schema,
        f.alice
            .request(SETTINGS, json!({ "serverId": f.server_id })),
    )
    .await["settings"]
        .clone();
    assert_eq!(settings["dndPaused"], true);
    assert!(settings["dndPausedUntil"].is_string());

    f.send(&f.alice, &f.general, "hi carol").await;
    assert_eq!(f.unread_count(&f.carol).await, 1);
    let result = f
        .execute(&f.carol, "notifications.mark_all_read", json!({}), None)
        .await;
    assert_eq!(result["status"], "SUCCESS", "{result}");
    assert_eq!(result["payload"]["marked"], 1);
    assert_eq!(f.unread_count(&f.carol).await, 0);
}

/// Roots over the caller's notifications in workspace `$s`.
const NOTIFICATION_ROOTS: &[&str] = &[
    "query($s: ID!) { myNotificationSettings(serverId: $s) { defaultLevel } }",
    "query($s: ID!) { myNotifications(serverId: $s) { items { id } } }",
    "query($s: ID!) { myUnreadNotificationCount(serverId: $s) }",
    "query($s: ID!) { mutedConversations(serverId: $s) { conversationId } }",
    "mutation($s: ID!) { markNotificationsRead(serverId: $s, \
     allBefore: \"2026-01-01T00:00:00Z\") }",
    "mutation($s: ID!) { setDoNotDisturb(serverId: $s, paused: true) { dndPaused } }",
    "mutation($s: ID!) { updateNotificationSettings(serverId: $s, input: { defaultLevel: NONE, \
     keywords: [], digest: OFF }) { defaultLevel } }",
];

/// Every notification root refuses a caller without a session and one outside the workspace,
/// and a guest nobody added to a channel sets no rule for it. None of them changes anything.
#[tokio::test]
async fn every_notification_root_refuses_callers_outside_the_workspace() {
    let f = setup().await;
    let t = Targets::conversation(&f.server_id, &f.general, &f.bob);
    let calls = t.calls(&[NOTIFICATION_ROOTS, CONVERSATION_NOTIFICATION_ROOTS]);
    assert_each_refused(&f.schema, &calls, "UNAUTHENTICATED", anonymous_request).await;
    let olive = f.ctx.outsider("nt-olive").await;
    assert_each_refused_as(&f.schema, &olive, &calls, "FORBIDDEN").await;
    let gina = f
        .ctx
        .newcomer(&f.server_id, "nt-gina", ServerMemberRole::Guest)
        .await;
    let rules = t.calls(&[CONVERSATION_NOTIFICATION_ROOTS]);
    assert_each_refused_as(&f.schema, &gina, &rules, "NOT_FOUND").await;

    let conv = f.conversation_level(&f.alice, &f.general).await;
    assert_eq!(
        (&conv["isMuted"], &conv["notificationLevel"]),
        (&json!(false), &Value::Null)
    );
}

/// An id that names nothing is `NOT_FOUND`; a malformed one is `VALIDATION`.
#[tokio::test]
async fn every_notification_root_answers_unknown_and_malformed_ids() {
    let f = setup().await;
    let nowhere = Targets::conversation(&f.server_id, &unknown_id(), &f.bob);
    let calls = nowhere.calls(&[CONVERSATION_NOTIFICATION_ROOTS]);
    assert_each_refused_as(&f.schema, &f.alice, &calls, "NOT_FOUND").await;

    let mut malformed = Targets::conversation(&f.server_id, "not-an-id", &f.bob);
    let mut calls = malformed.calls(&[CONVERSATION_NOTIFICATION_ROOTS]);
    malformed.server = "not-an-id".to_string();
    calls.extend(malformed.calls(&[NOTIFICATION_ROOTS]));
    let ids = json!({ "serverId": f.server_id, "ids": ["not-an-id"] });
    calls.push((MARK_NOTIFICATIONS_READ, ids));
    assert_each_refused_as(&f.schema, &f.alice, &calls, "VALIDATION").await;
}

const MUTED: &str =
    "query($s: ID!) { muted: mutedConversations(serverId: $s) { conversationId mutedUntil } }";

/// `mutedConversations` lists the caller's mutes in the workspace asked about only, and a mute
/// names a conversation of the workspace it is set in.
#[tokio::test]
async fn muted_conversations_stay_in_their_workspace() {
    let f = setup().await;
    let other = f.ctx.create_server("nt-other").await.id.to_string();
    f.ctx.join(&other, &f.alice, ServerMemberRole::Owner).await;
    let elsewhere = create_channel(&f.schema, &f.alice, &other, "elsewhere", false).await;
    let mute = |server_id: &str, conversation_id: &str| {
        let input = json!({ "serverId": server_id, "conversationId": conversation_id });
        f.alice.request(MUTE, json!({ "input": input }))
    };
    exec_ok(&f.schema, mute(&f.server_id, &f.general)).await;
    exec_ok(&f.schema, mute(&other, &elsewhere)).await;
    let code = exec_err_code(&f.schema, mute(&f.server_id, &elsewhere)).await;
    assert_eq!(code, "NOT_FOUND", "a conversation of another workspace");

    for (server_id, muted) in [(&f.server_id, &f.general), (&other, &elsewhere)] {
        let data = exec_ok(&f.schema, f.alice.request(MUTED, json!({ "s": server_id }))).await;
        assert_eq!(
            data["muted"],
            json!([{ "conversationId": muted, "mutedUntil": null }])
        );
    }
}

/// Alice reacting to bob's message tells bob: a `NotificationDue` with the emoji and the
/// reactor, and one `REACTION` entry. Carol's later reaction re-surfaces that same entry unread
/// with her emoji. Removing a reaction and reacting to one's own message tell nobody, and a
/// reaction replacing the entry while it is unread and recent updates it without an event.
#[tokio::test]
async fn reactions_notify_the_author_with_one_resurfacing_entry() {
    let f = setup().await;
    let msg = f.send(&f.bob, &f.general, "shipped the release").await;
    let before = f.notification_events().len();

    f.react(&f.alice, &f.general, &msg, "\u{1f44d}").await;
    let bob_id = f.bob.user_id.to_string();
    assert_eq!(
        f.notification_events()[before..],
        [(
            bob_id.clone(),
            "reaction".to_string(),
            Some("\u{1f44d}".to_string()),
            Some(f.alice.user_id.to_string()),
        )]
    );
    let entries = f.notifications(&f.bob).await;
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!(entry["messageId"], msg.as_str());
    assert_eq!(entry["reason"], "REACTION");
    assert_eq!(entry["reactionEmoji"], "\u{1f44d}");
    assert_eq!(entry["reactedBy"]["id"], f.alice.user_id.to_string());
    assert_eq!(entry["reactedBy"]["username"], "nt-alice");
    assert_eq!(entry["message"]["text"], "shipped the release");
    let entry_id = entry["id"].as_str().expect("id").to_string();
    assert_eq!(
        f.mark_read(&f.bob, Some(vec![entry_id.clone()]), None)
            .await,
        1
    );
    assert_eq!(f.unread_count(&f.bob).await, 0);

    f.react(&f.carol, &f.general, &msg, "\u{1f389}").await;
    let entries = f.notifications(&f.bob).await;
    assert_eq!(entries.len(), 1, "one entry per message");
    assert_eq!(entries[0]["id"], entry_id.as_str());
    assert_eq!(entries[0]["readAt"], Value::Null);
    assert_eq!(entries[0]["reactionEmoji"], "\u{1f389}");
    assert_eq!(entries[0]["reactedBy"]["username"], "nt-carol");
    assert_eq!(f.unread_count(&f.bob).await, 1);

    // Message notifications carry no reaction.
    let alice_entries = f.notifications(&f.alice).await;
    assert_eq!(alice_entries[0]["reason"], "ALL");
    assert_eq!(alice_entries[0]["reactionEmoji"], Value::Null);
    assert_eq!(alice_entries[0]["reactedBy"], Value::Null);

    let before = f.notification_events().len();
    f.react(&f.alice, &f.general, &msg, "\u{1f44d}").await;
    f.react(&f.bob, &f.general, &msg, "\u{1f680}").await;
    assert!(
        f.notification_events()[before..].is_empty(),
        "a removed reaction and an own reaction notify nobody"
    );
    assert_eq!(f.notifications(&f.bob).await.len(), 1);
    assert_eq!(f.unread_count(&f.bob).await, 1);

    // Reacting again while the entry is unread and recent updates it without another event.
    f.react(&f.alice, &f.general, &msg, "\u{1f44d}").await;
    assert!(
        f.notification_events()[before..].is_empty(),
        "an unread entry from the last minutes is updated silently"
    );
    let entries = f.notifications(&f.bob).await;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["reactionEmoji"], "\u{1f44d}");
    assert_eq!(entries[0]["reactedBy"]["username"], "nt-alice");
}

/// With `reactions: false` a reaction stores and announces nothing; leaving the field out of a
/// later update keeps it off.
#[tokio::test]
async fn reactions_setting_off_yields_nothing() {
    let f = setup().await;
    let saved = f
        .update_settings(
            &f.bob,
            json!({ "defaultLevel": "ALL", "keywords": [], "dnd": null, "digest": "OFF",
                    "reactions": false }),
        )
        .await;
    assert_eq!(saved["reactions"], false);
    let kept = f
        .update_settings(&f.bob, settings_input("MENTIONS", &[], "OFF"))
        .await;
    assert_eq!(kept["reactions"], false);

    let msg = f.send(&f.bob, &f.general, "quiet please").await;
    let before = f.notification_events().len();
    f.react(&f.alice, &f.general, &msg, "\u{1f44d}").await;
    assert!(f.notification_events()[before..].is_empty());
    assert!(f.notifications(&f.bob).await.is_empty());
}

/// From the palette, with only the focused conversation in the context, posting, reading the
/// recent messages and marking read act on that conversation.
#[tokio::test]
async fn palette_conversation_commands_act_on_the_focused_conversation() {
    let f = setup().await;
    f.ctx.seed_capabilities().await;

    let result = f
        .execute(
            &f.bob,
            "chat.post_message",
            json!({ "text": "from the palette" }),
            Some(&f.general),
        )
        .await;
    assert_eq!(result["status"], "SUCCESS", "{result}");
    assert_eq!(result["payload"]["conversation_id"], json!(f.general));

    let result = f
        .execute(
            &f.bob,
            "chat.get_recent_messages",
            json!({}),
            Some(&f.general),
        )
        .await;
    assert_eq!(result["status"], "SUCCESS", "{result}");
    let messages = result["payload"]["messages"].as_array().expect("messages");
    assert!(
        messages.iter().any(|m| m["text"] == "from the palette"),
        "{result}"
    );

    let result = f
        .execute(&f.carol, "chat.mark_as_read", json!({}), Some(&f.general))
        .await;
    assert_eq!(result["status"], "SUCCESS", "{result}");
}

impl Fixture {
    /// `who`'s `(count, unreadAfter)` for `conversation_id`; `None` when nothing there is unread.
    async fn unread_in(&self, who: &Caller, conversation_id: &str) -> Option<(i64, DateTime<Utc>)> {
        let vars = json!({ "workspaceId": self.server_id });
        let data = exec_ok(&self.schema, who.request(UNREAD_AFTER, vars)).await;
        data["unreadCounts"]
            .as_array()
            .expect("counts")
            .iter()
            .find(|c| c["conversationId"] == conversation_id)
            .map(|c| {
                let count = c["count"].as_i64().expect("count");
                (count, timestamp(&c["unreadAfter"]))
            })
    }

    fn unread_input(&self, conversation_id: &str, message_id: &str) -> Value {
        json!({ "input": {
            "workspaceId": self.server_id, "conversationId": conversation_id,
            "messageId": message_id,
        } })
    }

    async fn mark_unread(&self, who: &Caller, conversation_id: &str, message_id: &str) {
        let vars = self.unread_input(conversation_id, message_id);
        let data = exec_ok(&self.schema, who.request(MARK_AS_UNREAD, vars)).await;
        assert_eq!(data["markAsUnread"], true);
    }

    async fn read_up_to(&self, who: &Caller, conversation_id: &str, read_at: DateTime<Utc>) {
        let vars = json!({ "input": {
            "workspaceId": self.server_id, "conversationId": conversation_id,
            "readAt": read_at.to_rfc3339(),
        } });
        exec_ok(&self.schema, who.request(MARK_AS_READ, vars)).await;
    }

    async fn sent_at(
        &self,
        who: &Caller,
        conversation_id: &str,
        message_id: &str,
    ) -> DateTime<Utc> {
        let vars = json!({
            "serverId": self.server_id, "conversationId": conversation_id, "messageId": message_id,
        });
        let data = exec_ok(&self.schema, who.request(SENT_AT, vars)).await;
        timestamp(&data["message"]["sentAt"])
    }

    async fn joined_at(&self, who: &Caller, conversation_id: &str) -> DateTime<Utc> {
        let row = self
            .ctx
            .conn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT joined_at FROM conversation_member \
                 WHERE user_id = $1 AND conversation_id = $2::uuid",
                [uuid::Uuid::from(who.user_id).into(), conversation_id.into()],
            ))
            .await
            .expect("joined_at")
            .expect("row");
        row.try_get("", "joined_at").expect("joined_at")
    }

    /// How many read marker rows `who` has for `conversation_id`.
    async fn stored_markers(&self, who: &Caller, conversation_id: &str) -> i64 {
        let row = self
            .ctx
            .conn
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT count(*) AS n FROM conversation_read_state \
                 WHERE user_id = $1 AND conversation_id = $2::uuid",
                [uuid::Uuid::from(who.user_id).into(), conversation_id.into()],
            ))
            .await
            .expect("count")
            .expect("row");
        row.try_get("", "n").expect("n")
    }

    /// `(userId, conversationId)` of every `ReadMarkerRewound` emitted so far.
    fn rewinds(&self) -> Vec<(String, String)> {
        self.events
            .events()
            .iter()
            .filter_map(|event| match event {
                WorkspaceEvent::ReadMarkerRewound {
                    user_id,
                    conversation_id,
                    ..
                } => Some((user_id.to_string(), conversation_id.to_string())),
                _ => None,
            })
            .collect()
    }
}

fn timestamp(value: &Value) -> DateTime<Utc> {
    value
        .as_str()
        .expect("timestamp")
        .parse()
        .expect("RFC 3339 timestamp")
}

/// Just before `sent_at`, where a marker makes that message the first unread one.
fn just_before(sent_at: DateTime<Utc>) -> DateTime<Utc> {
    sent_at - TimeDelta::microseconds(1)
}

/// `unreadAfter` follows the marker: the join time before any read, the read time after one, and
/// just before the message after a rewind.
#[tokio::test]
async fn unread_after_says_where_the_unread_messages_begin() {
    let f = setup().await;
    let first = f.send(&f.alice, &f.general, "first").await;
    let second = f.send(&f.alice, &f.general, "second").await;
    let first_at = f.sent_at(&f.carol, &f.general, &first).await;

    let joined_at = f.joined_at(&f.carol, &f.general).await;
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await,
        Some((2, joined_at)),
        "never read: from the join"
    );

    f.read_up_to(&f.carol, &f.general, first_at).await;
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await,
        Some((1, first_at)),
        "read: from the read"
    );

    let second_at = f.sent_at(&f.carol, &f.general, &second).await;
    f.read_up_to(&f.carol, &f.general, second_at).await;
    assert_eq!(f.unread_in(&f.carol, &f.general).await, None);
    f.mark_unread(&f.carol, &f.general, &first).await;
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await,
        Some((2, just_before(first_at))),
        "rewound: from just before the message"
    );
}

/// Without a marker, marking a message after the baseline changes nothing: everything since the
/// join stays unread, and nothing is emitted.
#[tokio::test]
async fn a_rewind_without_a_marker_keeps_everything_unread() {
    let f = setup().await;
    let mut messages = Vec::new();
    for text in ["one", "two", "three", "four", "five"] {
        messages.push(f.send(&f.alice, &f.general, text).await);
    }
    let joined_at = f.joined_at(&f.carol, &f.general).await;
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await,
        Some((5, joined_at))
    );

    f.mark_unread(&f.carol, &f.general, &messages[2]).await;
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await,
        Some((5, joined_at)),
        "all five stay unread"
    );
    assert_eq!(f.stored_markers(&f.carol, &f.general).await, 0);
    assert_eq!(f.rewinds(), Vec::<(String, String)>::new());
}

/// Without a marker, a message older than the join writes one just before it, so the unread
/// messages reach back past the join.
#[tokio::test]
async fn a_rewind_without_a_marker_to_before_the_join_writes_one() {
    let f = setup().await;
    let channel = create_channel(&f.schema, &f.alice, &f.server_id, "history", false).await;
    let older = f.send(&f.alice, &channel, "before carol joined").await;
    f.join(&f.carol, &channel).await;
    f.send(&f.alice, &channel, "after carol joined").await;
    let joined_at = f.joined_at(&f.carol, &channel).await;
    assert_eq!(f.unread_in(&f.carol, &channel).await, Some((1, joined_at)));

    f.mark_unread(&f.carol, &channel, &older).await;
    let older_at = f.sent_at(&f.carol, &channel, &older).await;
    assert!(older_at < joined_at);
    assert_eq!(
        f.unread_in(&f.carol, &channel).await,
        Some((2, just_before(older_at)))
    );
    assert_eq!(f.stored_markers(&f.carol, &channel).await, 1);
    assert_eq!(
        f.rewinds(),
        [(f.carol.user_id.to_string(), channel.clone())]
    );
}

/// The count after a rewind holds the message and later ones, and leaves out the person's own
/// messages, thread replies and deleted messages. Notifications stay as they were.
#[tokio::test]
async fn a_rewind_counts_from_the_message_and_leaves_notifications_alone() {
    let f = setup().await;
    f.send(&f.alice, &f.general, "before").await;
    let from = f.send(&f.alice, &f.general, &mention(&f.carol)).await;
    f.send(&f.carol, &f.general, "carol's own").await;
    let reply = json!({ "input": {
        "serverId": f.server_id, "conversationId": f.general,
        "rootMessageId": from, "text": "a reply",
    } });
    exec_ok(&f.schema, f.alice.request(REPLY, reply)).await;
    let deleted = f.send(&f.alice, &f.general, "gone").await;
    let delete = json!({ "input": {
        "serverId": f.server_id, "conversationId": f.general, "messageId": deleted,
    } });
    exec_ok(&f.schema, f.alice.request(DELETE_MESSAGE, delete)).await;
    f.send(&f.alice, &f.general, "later").await;

    // Reading everything also reads the mention's notification.
    f.read_up_to(&f.carol, &f.general, Utc::now()).await;
    assert_eq!(f.unread_in(&f.carol, &f.general).await, None);
    assert_eq!(f.unread_count(&f.carol).await, 0);

    f.mark_unread(&f.carol, &f.general, &from).await;
    let from_at = f.sent_at(&f.carol, &f.general, &from).await;
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await,
        Some((2, just_before(from_at))),
        "the message and the later one"
    );
    assert_eq!(
        f.unread_count(&f.carol).await,
        0,
        "the read notification stays read"
    );
    assert_eq!(f.unread_in(&f.bob, &f.general).await.map(|u| u.0), Some(4));
}

/// `markAsRead` moves a rewound marker forward again, and an older time still never moves it back.
#[tokio::test]
async fn only_a_rewind_moves_the_marker_back() {
    let f = setup().await;
    let first = f.send(&f.alice, &f.general, "first").await;
    let second = f.send(&f.alice, &f.general, "second").await;
    let first_at = f.sent_at(&f.carol, &f.general, &first).await;
    let second_at = f.sent_at(&f.carol, &f.general, &second).await;
    f.read_up_to(&f.carol, &f.general, second_at).await;

    f.read_up_to(&f.carol, &f.general, first_at).await;
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await,
        None,
        "an older read time does not move back"
    );

    f.mark_unread(&f.carol, &f.general, &second).await;
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await,
        Some((1, just_before(second_at)))
    );
    f.read_up_to(&f.carol, &f.general, second_at).await;
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await,
        None,
        "a later read moves forward again"
    );
}

/// A marker already before the message stays, and then nothing is emitted.
#[tokio::test]
async fn a_rewind_past_the_marker_changes_nothing_and_stays_quiet() {
    let f = setup().await;
    let first = f.send(&f.alice, &f.general, "first").await;
    let second = f.send(&f.alice, &f.general, "second").await;
    let first_at = f.sent_at(&f.carol, &f.general, &first).await;
    f.read_up_to(&f.carol, &f.general, first_at).await;

    f.mark_unread(&f.carol, &f.general, &second).await;
    assert_eq!(f.unread_in(&f.carol, &f.general).await, Some((1, first_at)));
    assert_eq!(f.rewinds(), Vec::<(String, String)>::new());

    f.mark_unread(&f.carol, &f.general, &first).await;
    assert_eq!(
        f.rewinds(),
        [(f.carol.user_id.to_string(), f.general.clone())]
    );
}

/// The refusals through the whole stack: a thread reply is `VALIDATION`; a message of another
/// conversation, a deleted one and an unknown id all answer the same `NOT_FOUND`.
#[tokio::test]
async fn mark_as_unread_refuses_what_it_cannot_mark() {
    let f = setup().await;
    let root = f.send(&f.alice, &f.general, "root").await;
    let reply = json!({ "input": {
        "serverId": f.server_id, "conversationId": f.general,
        "rootMessageId": root, "text": "a reply",
    } });
    let reply = exec_ok(&f.schema, f.alice.request(REPLY, reply)).await["msg"]["id"]
        .as_str()
        .expect("reply id")
        .to_string();
    let refused = |vars: Value| exec_err_code(&f.schema, f.carol.request(MARK_AS_UNREAD, vars));
    assert_eq!(
        refused(f.unread_input(&f.general, &reply)).await,
        "VALIDATION"
    );

    let dm = f.create_dm(&f.alice, &f.bob).await;
    let elsewhere = f.send(&f.alice, &dm, "elsewhere").await;
    assert_eq!(
        refused(f.unread_input(&f.general, &elsewhere)).await,
        "NOT_FOUND"
    );
    assert_eq!(
        refused(f.unread_input(&f.general, &unknown_id())).await,
        "NOT_FOUND"
    );
    let gone = f.send(&f.alice, &f.general, "gone").await;
    let delete = json!({ "input": {
        "serverId": f.server_id, "conversationId": f.general, "messageId": gone,
    } });
    exec_ok(&f.schema, f.alice.request(DELETE_MESSAGE, delete)).await;
    assert_eq!(
        refused(f.unread_input(&f.general, &gone)).await,
        "NOT_FOUND"
    );
    assert_eq!(f.rewinds(), Vec::<(String, String)>::new());
}

/// `chat.mark_as_unread` runs from the selected message, and takes the message as an arg too.
#[tokio::test]
async fn the_mark_as_unread_command_rewinds_the_marker() {
    let f = setup().await;
    let first = f.send(&f.alice, &f.general, "first").await;
    let second = f.send(&f.alice, &f.general, "second").await;
    f.read_up_to(&f.carol, &f.general, Utc::now()).await;

    let selected = exec_ok(
        &f.schema,
        f.carol.request(
            EXECUTE,
            json!({
                "commandId": "chat.mark_as_unread",
                "args": {},
                "context": {
                    "workspaceId": f.server_id, "conversationId": f.general,
                    "selectedMessageId": second,
                },
            }),
        ),
    )
    .await;
    assert_eq!(selected["result"]["status"], "SUCCESS", "{selected}");
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await.map(|u| u.0),
        Some(1)
    );

    let result = f
        .execute(
            &f.carol,
            "chat.mark_as_unread",
            json!({ "message_id": first }),
            Some(&f.general),
        )
        .await;
    assert_eq!(result["status"], "SUCCESS", "{result}");
    assert_eq!(
        f.unread_in(&f.carol, &f.general).await.map(|u| u.0),
        Some(2)
    );
}

impl Fixture {
    /// `who` tells the other member of `conversation_id` they read up to `read_up_to`; whether
    /// the receipt moved.
    async fn send_receipt(
        &self,
        who: &Caller,
        conversation_id: &str,
        read_up_to: DateTime<Utc>,
    ) -> bool {
        let vars = json!({ "input": {
            "workspaceId": self.server_id, "conversationId": conversation_id,
            "readUpTo": read_up_to.to_rfc3339(),
        } });
        exec_ok(&self.schema, who.request(SEND_READ_RECEIPT, vars)).await["sendReadReceipt"]
            .as_bool()
            .expect("sendReadReceipt")
    }

    /// `(peerReadUpTo, myReadUpTo)` as `who` sees them in `conversation_id`.
    async fn receipt(
        &self,
        who: &Caller,
        conversation_id: &str,
    ) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
        let vars = json!({ "workspaceId": self.server_id, "conversationId": conversation_id });
        let data = exec_ok(&self.schema, who.request(DIRECT_READ_RECEIPT, vars)).await;
        let time = |field: &str| {
            let value = &data["receipt"][field];
            (!value.is_null()).then(|| timestamp(value))
        };
        (time("peerReadUpTo"), time("myReadUpTo"))
    }

    /// `(userId, readUpTo)` of every `ReadReceiptAdvanced` emitted so far.
    fn receipt_events(&self) -> Vec<(String, DateTime<Utc>)> {
        self.events
            .events()
            .iter()
            .filter_map(|event| match event {
                WorkspaceEvent::ReadReceiptAdvanced {
                    user_id,
                    read_up_to,
                    ..
                } => Some((user_id.to_string(), *read_up_to)),
                _ => None,
            })
            .collect()
    }
}

/// A receipt in a DM shows to the other member as theirs and to the reader as their own, stops
/// at the newest message read, and never moves back.
#[tokio::test]
async fn a_read_receipt_tells_the_other_member_how_far_someone_read() {
    let f = setup().await;
    let dm = f.create_dm(&f.alice, &f.bob).await;
    let first = f.send(&f.alice, &dm, "first").await;
    let second = f.send(&f.alice, &dm, "second").await;
    let first_at = f.sent_at(&f.bob, &dm, &first).await;
    let second_at = f.sent_at(&f.bob, &dm, &second).await;
    assert_eq!(f.receipt(&f.alice, &dm).await, (None, None));

    assert!(f.send_receipt(&f.bob, &dm, first_at).await);
    assert_eq!(f.receipt(&f.alice, &dm).await, (Some(first_at), None));
    assert_eq!(f.receipt(&f.bob, &dm).await, (None, Some(first_at)));

    assert!(f.send_receipt(&f.bob, &dm, Utc::now()).await);
    assert!(!f.send_receipt(&f.bob, &dm, first_at).await, "never back");
    assert_eq!(f.receipt(&f.alice, &dm).await, (Some(second_at), None));
    let bob = f.bob.user_id.to_string();
    assert_eq!(
        f.receipt_events(),
        [(bob.clone(), first_at), (bob, second_at)],
        "one event for each time the receipt moved"
    );
    assert_eq!(
        f.unread_in(&f.bob, &dm).await.map(|u| u.0),
        Some(2),
        "a receipt marks nothing read"
    );
}

/// Nothing that moves the read marker sends a receipt or moves one: `markAsRead`,
/// `markAllAsRead`, `markAsUnread` and `chat.mark_as_read`.
#[tokio::test]
async fn marking_read_or_unread_leaves_the_read_receipt_alone() {
    let f = setup().await;
    let dm = f.create_dm(&f.alice, &f.bob).await;
    let first = f.send(&f.alice, &dm, "first").await;
    let first_at = f.sent_at(&f.bob, &dm, &first).await;

    let mut expected = None;
    for _ in 0..2 {
        let events = f.receipt_events();
        f.read_up_to(&f.bob, &dm, Utc::now()).await;
        assert_eq!(f.receipt(&f.alice, &dm).await, (expected, None));

        f.mark_unread(&f.bob, &dm, &first).await;
        assert_eq!(f.receipt(&f.alice, &dm).await, (expected, None));

        let workspace = json!({ "workspaceId": f.server_id });
        exec_ok(&f.schema, f.bob.request(MARK_ALL_AS_READ, workspace)).await;
        assert_eq!(f.unread_in(&f.bob, &dm).await, None);
        assert_eq!(f.receipt(&f.alice, &dm).await, (expected, None));

        f.mark_unread(&f.bob, &dm, &first).await;
        let result = f
            .execute(&f.bob, "chat.mark_as_read", json!({}), Some(&dm))
            .await;
        assert_eq!(result["status"], "SUCCESS", "{result}");
        assert_eq!(f.unread_in(&f.bob, &dm).await, None);
        assert_eq!(f.receipt(&f.alice, &dm).await, (expected, None));
        assert_eq!(f.receipt_events(), events);

        // The same again with a receipt at the first message and a newer one after it.
        if expected.is_none() {
            assert!(f.send_receipt(&f.bob, &dm, first_at).await);
            f.send(&f.alice, &dm, "second").await;
            expected = Some(first_at);
        }
    }
}

/// The caller's mute of #general as `mutedConversations` reports it: `None` when not muted,
/// else its `mutedUntil` (null for a mute without an end).
async fn general_mute(f: &Fixture, who: &Caller) -> Option<Value> {
    let data = exec_ok(&f.schema, who.request(MUTED, json!({ "s": f.server_id }))).await;
    data["muted"]
        .as_array()
        .expect("muted")
        .iter()
        .find(|m| m["conversationId"] == json!(f.general))
        .map(|m| m["mutedUntil"].clone())
}

/// `notifications.mute_conversation` and `notifications.unmute_conversation` act on the focused
/// conversation as `muteConversation` and `unmuteConversation` do, with no capability grant.
#[tokio::test]
async fn mute_commands_mute_and_unmute_the_focused_conversation() {
    let f = setup().await;
    let before = Utc::now();

    let result = f
        .execute(
            &f.bob,
            "notifications.mute_conversation",
            json!({ "duration": "8h" }),
            Some(&f.general),
        )
        .await;
    assert_eq!(result["status"], "SUCCESS", "{result}");
    let until = timestamp(&general_mute(&f, &f.bob).await.expect("muted"));
    assert!((until - before - TimeDelta::hours(8)).num_minutes().abs() <= 1);
    assert_eq!(
        f.conversation_level(&f.bob, &f.general).await["isMuted"],
        true
    );
    assert_eq!(general_mute(&f, &f.carol).await, None, "only bob's");

    let result = f
        .execute(
            &f.bob,
            "notifications.unmute_conversation",
            json!({}),
            Some(&f.general),
        )
        .await;
    assert_eq!(result["status"], "SUCCESS", "{result}");
    assert_eq!(general_mute(&f, &f.bob).await, None);

    let result = f
        .execute(
            &f.bob,
            "notifications.mute_conversation",
            json!({ "duration": "forever", "conversation_id": f.general }),
            None,
        )
        .await;
    assert_eq!(result["payload"]["muted_until"], Value::Null, "{result}");
    assert_eq!(general_mute(&f, &f.bob).await, Some(Value::Null));
    let conv = f.conversation_level(&f.bob, &f.general).await;
    assert_eq!(conv["notificationLevel"], "NONE");

    let at = "2099-06-01T09:00:00+02:00";
    f.execute(
        &f.bob,
        "notifications.mute_conversation",
        json!({ "duration": "until", "until": at }),
        Some(&f.general),
    )
    .await;
    let until = timestamp(&general_mute(&f, &f.bob).await.expect("muted"));
    assert_eq!(until, timestamp(&json!(at)));
    let conv = f.conversation_level(&f.bob, &f.general).await;
    assert_eq!(
        conv["notificationLevel"],
        Value::Null,
        "a timed mute clears NONE"
    );
}

/// `until_tomorrow` ends at 09:00 tomorrow in the timezone of the caller's daily
/// do-not-disturb window, and in UTC without one.
#[tokio::test]
async fn mute_until_tomorrow_follows_the_do_not_disturb_timezone() {
    let f = setup().await;
    f.update_settings(
        &f.carol,
        json!({
            "defaultLevel": "ALL", "keywords": [], "digest": "OFF",
            "dnd": { "start": "22:00", "end": "07:00", "timezone": "Asia/Tokyo" },
        }),
    )
    .await;
    // Tokyo keeps UTC+9 all year.
    let tokyo = chrono::FixedOffset::east_opt(9 * 3600).expect("offset");
    let utc = chrono::FixedOffset::east_opt(0).expect("offset");
    for (who, zone) in [(&f.carol, tokyo), (&f.bob, utc)] {
        let before = Utc::now();
        let result = f
            .execute(
                who,
                "notifications.mute_conversation",
                json!({ "duration": "until_tomorrow" }),
                Some(&f.general),
            )
            .await;
        assert_eq!(result["status"], "SUCCESS", "{result}");
        let until = timestamp(&general_mute(&f, who).await.expect("muted"));
        let local = until.with_timezone(&zone);
        assert_eq!(local.format("%H:%M").to_string(), "09:00", "{zone}");
        assert_eq!(
            local.date_naive(),
            before.with_timezone(&zone).date_naive() + chrono::Days::new(1),
            "{zone}"
        );
    }
}

/// A bad duration, an `until` in the past and a conversation the caller cannot read are
/// refused, and nothing is muted.
#[tokio::test]
async fn mute_commands_refuse_bad_input_and_unreadable_conversations() {
    let f = setup().await;
    let execute = |who: &Caller, args: Value, conversation: &str| {
        who.request(
            EXECUTE,
            json!({
                "commandId": "notifications.mute_conversation",
                "args": args,
                "context": { "workspaceId": f.server_id, "conversationId": conversation },
            }),
        )
    };
    for args in [
        json!({ "duration": "2h" }),
        json!({ "duration": "until", "until": "2001-01-01T00:00:00Z" }),
        json!({ "duration": "1h", "until": "2099-01-01T00:00:00Z" }),
    ] {
        let code = exec_err_code(&f.schema, execute(&f.bob, args.clone(), &f.general)).await;
        assert_eq!(code, "VALIDATION", "{args}");
    }
    assert_eq!(general_mute(&f, &f.bob).await, None);

    let secret = create_channel(&f.schema, &f.alice, &f.server_id, "secret", true).await;
    let code = exec_err_code(
        &f.schema,
        execute(&f.bob, json!({ "duration": "1h" }), &secret),
    )
    .await;
    assert_eq!(code, "NOT_FOUND");
}

const TOPIC: &str = r#"
query Topic($serverId: ID!, $conversationId: ID!) {
  conversation(serverId: $serverId, conversationId: $conversationId) { topic }
}
"#;

const PINNED: &str = r#"
query Pinned($serverId: ID!, $conversationId: ID!) {
  pinnedMessages(serverId: $serverId, conversationId: $conversationId) { id }
}
"#;

/// `chat.set_topic` and `chat.unpin_message` keep the rules of `updateConversationTopic` and
/// `unpinMessage`: a member changes neither a channel's topic nor someone else's pin, the owner
/// does both, an empty topic clears it and a topic past 512 characters is refused.
#[tokio::test]
async fn topic_and_unpin_commands_keep_the_mutations_rules() {
    let f = setup().await;
    f.ctx.seed_capabilities().await;
    let topic = |who: &Caller, topic: &str| {
        who.request(
            EXECUTE,
            json!({
                "commandId": "chat.set_topic",
                "args": { "topic": topic },
                "context": { "workspaceId": f.server_id, "conversationId": f.general },
            }),
        )
    };
    let read_topic = || async {
        exec_ok(&f.schema, f.bob.request(TOPIC, f.ids(&f.general))).await["conversation"]["topic"]
            .clone()
    };

    let code = exec_err_code(&f.schema, topic(&f.bob, "mine now")).await;
    assert_eq!(code, "FORBIDDEN");
    let data = exec_ok(&f.schema, topic(&f.alice, "  Release week ")).await;
    assert_eq!(data["result"]["payload"]["topic"], "Release week");
    assert_eq!(read_topic().await, "Release week");
    let code = exec_err_code(&f.schema, topic(&f.alice, &"a".repeat(513))).await;
    assert_eq!(code, "VALIDATION");
    assert_eq!(read_topic().await, "Release week");
    let data = exec_ok(&f.schema, topic(&f.alice, "")).await;
    assert_eq!(data["result"]["payload"]["topic"], Value::Null);
    assert_eq!(read_topic().await, Value::Null);

    let message = f.send(&f.carol, &f.general, "pin me").await;
    let pinned = || async {
        exec_ok(&f.schema, f.bob.request(PINNED, f.ids(&f.general))).await["pinnedMessages"]
            .as_array()
            .expect("pinned")
            .len()
    };
    let pin_command = |who: &Caller, command: &str| {
        who.request(
            EXECUTE,
            json!({
                "commandId": command,
                "args": {},
                "context": {
                    "workspaceId": f.server_id,
                    "conversationId": f.general,
                    "selectedMessageId": message,
                },
            }),
        )
    };
    exec_ok(&f.schema, pin_command(&f.carol, "chat.pin_message")).await;
    assert_eq!(pinned().await, 1);
    let code = exec_err_code(&f.schema, pin_command(&f.bob, "chat.unpin_message")).await;
    assert_eq!(code, "FORBIDDEN", "someone else's pin");
    assert_eq!(pinned().await, 1);
    let data = exec_ok(&f.schema, pin_command(&f.alice, "chat.unpin_message")).await;
    assert_eq!(data["result"]["payload"]["unpinned"], json!(message));
    assert_eq!(pinned().await, 0);
}
