#![cfg(feature = "db-tests")]

//! Read receipts of direct conversations against a real database: a receipt stops at the newest
//! message by the other person, only moves forward, and leaves the read marker alone.

mod support;

use chrono::{DateTime, Duration, Utc};
use rim_core::conversation::model::{ConversationId, ConversationType};
use rim_core::conversation_read_state::repository::ConversationReadStateRepository;
use rim_core::message::model::Message;
use rim_core::user::model::UserId;
use rim_infra_db::sea_orm_impl::conversation_read_state::SeaOrmConversationReadStateRepository;
use sea_orm::ConnectionTrait;

/// A direct conversation between Alice and Bob.
struct Dm {
    ctx: support::TestCtx,
    repo: SeaOrmConversationReadStateRepository,
    alice: UserId,
    bob: UserId,
    id: ConversationId,
}

impl Dm {
    async fn new() -> Self {
        let ctx = support::TestCtx::new().await;
        let alice = ctx.create_user("alice").await.id;
        let bob = ctx.create_user("bob").await.id;
        let server = ctx.create_server("Acme").await;
        let id = ctx
            .create_conversation(server.id, ConversationType::Direct)
            .await
            .id;
        let repo = SeaOrmConversationReadStateRepository::new(ctx.db.clone());
        Self {
            ctx,
            repo,
            alice,
            bob,
            id,
        }
    }

    async fn message(&self, from: UserId, text: &str) -> Message {
        self.ctx.create_message(self.id, from, text).await
    }

    /// Bob reads up to `up_to`.
    async fn bob_reads(&self, up_to: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.repo
            .advance_receipt(self.bob, self.id, up_to)
            .await
            .unwrap()
    }

    async fn receipts(&self) -> Vec<(UserId, DateTime<Utc>)> {
        self.repo.receipts(self.id).await.unwrap()
    }
}

#[tokio::test]
async fn a_receipt_advances_to_the_message_read_and_never_goes_back() {
    let dm = Dm::new().await;
    let first = dm.message(dm.alice, "first").await.sent_at;
    let second = dm.message(dm.alice, "second").await.sent_at;
    assert!(first < second);

    assert_eq!(dm.bob_reads(first).await, Some(first));
    assert_eq!(dm.bob_reads(first).await, None, "already there");
    assert_eq!(dm.bob_reads(second).await, Some(second));
    assert_eq!(dm.bob_reads(first).await, None, "never back");
    assert_eq!(dm.receipts().await, vec![(dm.bob, second)]);
}

#[tokio::test]
async fn a_receipt_stops_at_the_newest_message_by_the_other_person() {
    let dm = Dm::new().await;
    let from_alice = dm.message(dm.alice, "question").await.sent_at;
    let own = dm.message(dm.bob, "answer").await.sent_at;
    assert!(from_alice < own);

    let later = own + Duration::hours(1);
    assert_eq!(dm.bob_reads(later).await, Some(from_alice));
    assert_eq!(dm.bob_reads(later).await, None);
    assert_eq!(dm.receipts().await, vec![(dm.bob, from_alice)]);
}

#[tokio::test]
async fn thread_replies_and_messages_elsewhere_do_not_move_a_receipt() {
    let dm = Dm::new().await;
    let root = dm.message(dm.alice, "root").await.sent_at;
    let thread = dm.ctx.create_thread(dm.id).await;
    let reply = dm
        .ctx
        .create_thread_message(dm.id, thread.id, dm.alice, "reply")
        .await
        .sent_at;
    let other = dm.ctx.create_server("Beta").await;
    let elsewhere = dm
        .ctx
        .create_conversation(other.id, ConversationType::Direct)
        .await;
    let last = dm
        .ctx
        .create_message(elsewhere.id, dm.alice, "elsewhere")
        .await
        .sent_at;
    assert!(root < reply && reply < last);

    assert_eq!(dm.bob_reads(last).await, Some(root));
    assert_eq!(dm.bob_reads(last).await, None);
}

#[tokio::test]
async fn nothing_to_read_stores_no_receipt() {
    let dm = Dm::new().await;
    assert_eq!(dm.bob_reads(Utc::now()).await, None, "an empty DM");
    dm.message(dm.bob, "only mine").await;
    assert_eq!(dm.bob_reads(Utc::now()).await, None, "own messages only");
    let first = dm.message(dm.alice, "first").await.sent_at;
    assert_eq!(
        dm.bob_reads(first - Duration::microseconds(1)).await,
        None,
        "read before it was sent"
    );
    assert_eq!(dm.receipts().await, vec![]);
}

#[tokio::test]
async fn each_member_has_their_own_receipt_and_the_read_marker_stays_apart() {
    let dm = Dm::new().await;
    let from_alice = dm.message(dm.alice, "hello").await.sent_at;
    let from_bob = dm.message(dm.bob, "hi").await.sent_at;
    dm.bob_reads(from_alice).await;
    dm.repo
        .advance_receipt(dm.alice, dm.id, from_bob)
        .await
        .unwrap();
    let mut receipts = dm.receipts().await;
    receipts.sort_by_key(|(_, at)| *at);
    assert_eq!(receipts, vec![(dm.bob, from_alice), (dm.alice, from_bob)]);

    let markers = dm
        .ctx
        .db
        .query_one_raw(sea_orm::Statement::from_string(
            sea_orm::DbBackend::Postgres,
            "SELECT count(*) FROM conversation_read_state",
        ))
        .await
        .unwrap()
        .unwrap()
        .try_get_by_index::<i64>(0)
        .unwrap();
    assert_eq!(markers, 0, "a receipt writes no read marker");

    let now = Utc::now();
    dm.repo.upsert(dm.bob, dm.id, now).await.unwrap();
    dm.repo
        .mark_all_read(dm.bob, &[dm.id], now + Duration::seconds(1))
        .await
        .unwrap();
    assert!(
        dm.repo
            .rewind(dm.bob, dm.id, from_alice - Duration::seconds(1))
            .await
            .unwrap()
    );
    let mut after = dm.receipts().await;
    after.sort_by_key(|(_, at)| *at);
    assert_eq!(after, receipts, "the marker moves no receipt");
}
