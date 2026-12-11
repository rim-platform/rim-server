//! Background purges the composition root runs on a timer: stale attachment uploads are marked
//! failed and attachments of deleted messages are removed hourly, expired workspace state,
//! conversation invitations and ended sessions are deleted hourly, accounts whose deletion grace period ended are purged hourly, and stale remote
//! identities and idle peer pins are dropped hourly, and deleted projects are removed hourly once
//! their deletion is old enough. Each runs first a few minutes after boot and stops when the
//! shutdown signal changes.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use rim_core::auth::repository::SessionRepository;
use rim_core::conversation_member::repository::ConversationMemberRepository;
use rim_core::projects::repository::ProjectRepository;
use rim_core::relay::repository::RelayRepository;
use rim_core::s2s::repository::PeerServerRepository;
use rim_core::workspace_state::repository::WorkspaceStateRepository;
use rim_services::account_deletion::dto::PurgeRunDto;
use rim_services::account_deletion::service::AccountDeletionService;
use rim_services::message_attachment::service::MessageAttachmentService;

use crate::message_attachment::DefaultMessageAttachmentService;

/// Delay before the first run of each purge, so they stay out of the way of a starting server.
const FIRST_RUN_DELAY: Duration = Duration::from_secs(5 * 60);
/// Interval of the stale-attachment cleanup and the purge of deleted messages' attachments.
pub const ATTACHMENT_CLEANUP_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Interval of the workspace-state expiry purge.
pub const WORKSPACE_STATE_PURGE_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Interval of the conversation invitation expiry purge.
pub const CONVERSATION_INVITE_PURGE_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// How long a pending invitation to an encrypted conversation waits to be accepted.
pub const CONVERSATION_INVITE_TTL: chrono::Duration = chrono::Duration::days(30);
/// Interval of the purge of accounts whose deletion grace period ended.
pub const ACCOUNT_PURGE_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Interval of the purge of stale remote identities and idle peer pins.
pub const REMOTE_CACHE_PURGE_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// How long a cached remote identity is kept after it was fetched, unless its principal is held
/// here as a remote user.
pub const REMOTE_IDENTITY_RETENTION: chrono::Duration = chrono::Duration::days(30);
/// How long a peer's pin goes without a fetch or a request before it may be forgotten.
pub const PEER_PIN_IDLE: chrono::Duration = chrono::Duration::days(90);
/// Interval of the purge of revoked and expired sessions.
pub const SESSION_PURGE_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Interval of the purge of deleted projects.
pub const DELETED_PROJECT_PURGE_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// How long a deleted project's row is kept after the server stored the deletion, so an older
/// edit from a device that was offline can't bring the project back.
pub const DELETED_PROJECT_RETENTION: chrono::Duration = chrono::Duration::days(90);

/// Run `job` after [`FIRST_RUN_DELAY`] and then every `interval` until `shutdown` changes. A run
/// that falls behind delays the next one rather than bunching them.
async fn every<F, Fut>(interval: Duration, mut shutdown: watch::Receiver<bool>, mut job: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = ()>,
{
    let mut tick =
        tokio::time::interval_at(tokio::time::Instant::now() + FIRST_RUN_DELAY, interval);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => job().await,
            _ = shutdown.changed() => break,
        }
    }
}

/// Mark the uploads still pending or uploaded past the service's staleness threshold as failed.
/// Returns how many, `None` when the cleanup failed (logged).
pub async fn clean_stale_attachments(service: &dyn MessageAttachmentService) -> Option<u64> {
    match service
        .cleanup_stale_attachments(DefaultMessageAttachmentService::STALE_THRESHOLD_MINUTES)
        .await
    {
        Ok(count) => {
            crate::metrics::attachments_cleaned(count);
            tracing::info!(count, "marked stale attachment uploads failed");
            Some(count)
        }
        Err(e) => {
            tracing::error!(error = %e, "stale attachment cleanup failed");
            None
        }
    }
}

/// Delete the files and rows of attachments of deleted messages. Returns how many, `None` when
/// the purge failed (logged).
pub async fn purge_deleted_message_attachments(
    service: &dyn MessageAttachmentService,
) -> Option<u64> {
    match service.purge_deleted_message_attachments().await {
        Ok(count) => {
            if count > 0 {
                tracing::info!(count, "removed attachments of deleted messages");
            }
            Some(count)
        }
        Err(e) => {
            tracing::error!(error = %e, "purge of deleted messages' attachments failed");
            None
        }
    }
}

/// Delete the workspace state entries past their expiry. Returns how many, `None` when the
/// purge failed (logged).
pub async fn purge_expired_workspace_state(repo: &dyn WorkspaceStateRepository) -> Option<u64> {
    match repo.delete_expired().await {
        Ok(count) => {
            crate::metrics::workspace_state_purged(count);
            tracing::info!(count, "purged expired workspace state");
            Some(count)
        }
        Err(e) => {
            tracing::error!(error = %e, "workspace state expiry purge failed");
            None
        }
    }
}

/// Delete the pending conversation invitations older than [`CONVERSATION_INVITE_TTL`]. Returns
/// how many, `None` when the purge failed (logged).
pub async fn purge_expired_conversation_invites(
    repo: &dyn ConversationMemberRepository,
) -> Option<u64> {
    match repo
        .delete_pending_before(chrono::Utc::now() - CONVERSATION_INVITE_TTL)
        .await
    {
        Ok(count) => {
            crate::metrics::conversation_invites_expired(count);
            tracing::info!(count, "purged expired conversation invitations");
            Some(count)
        }
        Err(e) => {
            tracing::error!(error = %e, "conversation invitation expiry purge failed");
            None
        }
    }
}

/// Delete the sessions that sign nobody in any more: revoked ones and those past their expiry.
/// Returns how many, `None` when the purge failed (logged).
pub async fn purge_ended_sessions(repo: &dyn SessionRepository) -> Option<u64> {
    match repo.delete_ended(chrono::Utc::now()).await {
        Ok(count) => {
            crate::metrics::sessions_purged(count);
            tracing::info!(count, "purged revoked and expired sessions");
            Some(count)
        }
        Err(e) => {
            tracing::error!(error = %e, "session purge failed");
            None
        }
    }
}

/// Remove the rows of projects deleted more than [`DELETED_PROJECT_RETENTION`] ago. Returns how
/// many, `None` when the purge failed (logged).
pub async fn purge_deleted_projects(repo: &dyn ProjectRepository) -> Option<u64> {
    match repo
        .purge_deleted_before(chrono::Utc::now() - DELETED_PROJECT_RETENTION)
        .await
    {
        Ok(count) => {
            crate::metrics::deleted_projects_purged(count);
            tracing::info!(count, "purged deleted projects");
            Some(count)
        }
        Err(e) => {
            tracing::error!(error = %e, "deleted project purge failed");
            None
        }
    }
}

/// Purge the accounts whose deletion grace period ended by now. The service logs a line per
/// purged or failed account; this logs the run's totals when it did anything. Returns the run,
/// `None` when the due accounts could not be read (logged).
pub async fn purge_deleted_accounts(service: &dyn AccountDeletionService) -> Option<PurgeRunDto> {
    match service.purge_due(chrono::Utc::now(), false).await {
        Ok(run) => {
            if !run.purged.is_empty() || !run.failed.is_empty() {
                tracing::info!(
                    purged = run.purged.len(),
                    failed = run.failed.len(),
                    "purged accounts whose deletion grace period ended"
                );
            }
            Some(run)
        }
        Err(e) => {
            tracing::error!(error = %e, "account purge failed");
            None
        }
    }
}

/// Delete the cached remote identities fetched more than [`REMOTE_IDENTITY_RETENTION`] ago,
/// except those of remote users held here. Returns how many, `None` when the purge failed
/// (logged).
pub async fn purge_remote_identities(repo: &dyn RelayRepository) -> Option<u64> {
    match repo
        .purge_identities(chrono::Utc::now() - REMOTE_IDENTITY_RETENTION)
        .await
    {
        Ok(count) => {
            crate::metrics::remote_identities_purged(count);
            tracing::info!(count, "purged stale cached remote identities");
            Some(count)
        }
        Err(e) => {
            tracing::error!(error = %e, "remote identity cache purge failed");
            None
        }
    }
}

/// Forget the `active` peer pins idle for [`PEER_PIN_IDLE`] that nothing here refers to and
/// whose ids are not in `kept`, keeping each one's key-log head. Writes an `s2s.peer_forgotten`
/// audit line per peer. Returns how many, `None` when the purge failed (logged).
pub async fn forget_idle_peers(repo: &dyn PeerServerRepository, kept: &[String]) -> Option<u64> {
    match repo
        .forget_idle(chrono::Utc::now() - PEER_PIN_IDLE, kept)
        .await
    {
        Ok(forgotten) => {
            for server_id in &forgotten {
                tracing::info!(
                    target: "audit",
                    event = "s2s.peer_forgotten",
                    peer_server_id = %server_id,
                    "forgot an idle peer server's pin, keeping its key-log head"
                );
            }
            let count = forgotten.len() as u64;
            crate::metrics::peer_pins_forgotten(count);
            tracing::info!(count, "forgot idle peer pins");
            Some(count)
        }
        Err(e) => {
            tracing::error!(error = %e, "idle peer pin purge failed");
            None
        }
    }
}

/// Run [`purge_remote_identities`] and [`forget_idle_peers`] hourly until `shutdown` changes.
pub async fn run_remote_cache_purge(
    relay_repo: Arc<dyn RelayRepository>,
    peer_repo: Arc<dyn PeerServerRepository>,
    kept: Vec<String>,
    shutdown: watch::Receiver<bool>,
) {
    let kept = Arc::new(kept);
    every(REMOTE_CACHE_PURGE_INTERVAL, shutdown, || {
        let relay_repo = Arc::clone(&relay_repo);
        let peer_repo = Arc::clone(&peer_repo);
        let kept = Arc::clone(&kept);
        async move {
            purge_remote_identities(relay_repo.as_ref()).await;
            forget_idle_peers(peer_repo.as_ref(), &kept).await;
        }
    })
    .await;
}

/// Run [`purge_deleted_accounts`] hourly until `shutdown` changes.
pub async fn run_account_purge(
    service: Arc<dyn AccountDeletionService>,
    shutdown: watch::Receiver<bool>,
) {
    every(ACCOUNT_PURGE_INTERVAL, shutdown, || {
        let service = Arc::clone(&service);
        async move {
            purge_deleted_accounts(service.as_ref()).await;
        }
    })
    .await;
}

/// Run [`clean_stale_attachments`] and [`purge_deleted_message_attachments`] hourly until `shutdown` changes.
pub async fn run_attachment_cleanup(
    service: Arc<dyn MessageAttachmentService>,
    shutdown: watch::Receiver<bool>,
) {
    every(ATTACHMENT_CLEANUP_INTERVAL, shutdown, || {
        let service = Arc::clone(&service);
        async move {
            clean_stale_attachments(service.as_ref()).await;
            purge_deleted_message_attachments(service.as_ref()).await;
        }
    })
    .await;
}

/// Run [`purge_expired_workspace_state`] hourly until `shutdown` changes.
pub async fn run_workspace_state_purge(
    repo: Arc<dyn WorkspaceStateRepository>,
    shutdown: watch::Receiver<bool>,
) {
    every(WORKSPACE_STATE_PURGE_INTERVAL, shutdown, || {
        let repo = Arc::clone(&repo);
        async move {
            purge_expired_workspace_state(repo.as_ref()).await;
        }
    })
    .await;
}

/// Run [`purge_expired_conversation_invites`] hourly until `shutdown` changes.
pub async fn run_conversation_invite_purge(
    repo: Arc<dyn ConversationMemberRepository>,
    shutdown: watch::Receiver<bool>,
) {
    every(CONVERSATION_INVITE_PURGE_INTERVAL, shutdown, || {
        let repo = Arc::clone(&repo);
        async move {
            purge_expired_conversation_invites(repo.as_ref()).await;
        }
    })
    .await;
}

/// Run [`purge_deleted_projects`] hourly until `shutdown` changes.
pub async fn run_deleted_project_purge(
    repo: Arc<dyn ProjectRepository>,
    shutdown: watch::Receiver<bool>,
) {
    every(DELETED_PROJECT_PURGE_INTERVAL, shutdown, || {
        let repo = Arc::clone(&repo);
        async move {
            purge_deleted_projects(repo.as_ref()).await;
        }
    })
    .await;
}

/// Run [`purge_ended_sessions`] hourly until `shutdown` changes.
pub async fn run_session_purge(repo: Arc<dyn SessionRepository>, shutdown: watch::Receiver<bool>) {
    every(SESSION_PURGE_INTERVAL, shutdown, || {
        let repo = Arc::clone(&repo);
        async move {
            purge_ended_sessions(repo.as_ref()).await;
        }
    })
    .await;
}

#[cfg(test)]
mod tests {
    use rim_core::auth::repository::MockSessionRepository;
    use rim_core::conversation_member::repository::MockConversationMemberRepository;
    use rim_core::projects::repository::MockProjectRepository;
    use rim_core::relay::repository::MockRelayRepository;
    use rim_core::repository::error::{RepoError, RepoErrorKind};
    use rim_core::s2s::repository::MockPeerServerRepository;
    use rim_core::workspace_state::repository::MockWorkspaceStateRepository;
    use rim_services::ServiceError;
    use rim_services::account_deletion::service::MockAccountDeletionService;
    use rim_services::message_attachment::service::MockMessageAttachmentService;

    use super::*;
    use crate::metrics::test_support::{block_on, recorded};
    use crate::metrics::{
        ATTACHMENTS_CLEANED, CONVERSATION_INVITES_EXPIRED, DELETED_PROJECTS_PURGED,
        PEER_PINS_FORGOTTEN, REMOTE_IDENTITIES_PURGED, SESSIONS_PURGED, WORKSPACE_STATE_PURGED,
    };

    #[test]
    fn the_attachment_cleanup_uses_the_services_threshold_and_counts_what_it_marked() {
        let mut service = MockMessageAttachmentService::new();
        service
            .expect_cleanup_stale_attachments()
            .withf(|minutes| *minutes == DefaultMessageAttachmentService::STALE_THRESHOLD_MINUTES)
            .times(1)
            .returning(|_| Box::pin(async { Ok(3) }));
        let (count, got) = recorded(|| block_on(clean_stale_attachments(&service)));
        assert_eq!(count, Some(3));
        assert_eq!(got.counter(ATTACHMENTS_CLEANED, &[]), 3);
    }

    #[test]
    fn a_failed_attachment_cleanup_counts_nothing() {
        let mut service = MockMessageAttachmentService::new();
        service
            .expect_cleanup_stale_attachments()
            .returning(|_| Box::pin(async { Err(ServiceError::NotFound) }));
        let (count, got) = recorded(|| block_on(clean_stale_attachments(&service)));
        assert_eq!(count, None);
        assert_eq!(got.counter(ATTACHMENTS_CLEANED, &[]), 0);
    }

    #[test]
    fn the_workspace_state_purge_counts_what_it_deleted() {
        let mut repo = MockWorkspaceStateRepository::new();
        repo.expect_delete_expired()
            .times(1)
            .returning(|| Box::pin(async { Ok(7) }));
        let (count, got) = recorded(|| block_on(purge_expired_workspace_state(&repo)));
        assert_eq!(count, Some(7));
        assert_eq!(got.counter(WORKSPACE_STATE_PURGED, &[]), 7);
    }

    #[test]
    fn the_invitation_purge_deletes_those_older_than_30_days_and_counts_them() {
        let mut repo = MockConversationMemberRepository::new();
        repo.expect_delete_pending_before()
            .withf(|cutoff| {
                let age = chrono::Utc::now() - *cutoff;
                age >= CONVERSATION_INVITE_TTL
                    && age < CONVERSATION_INVITE_TTL + chrono::Duration::minutes(1)
            })
            .times(1)
            .returning(|_| Box::pin(async { Ok(4) }));
        let (count, got) = recorded(|| block_on(purge_expired_conversation_invites(&repo)));
        assert_eq!(count, Some(4));
        assert_eq!(got.counter(CONVERSATION_INVITES_EXPIRED, &[]), 4);
        assert_eq!(CONVERSATION_INVITE_TTL, chrono::Duration::days(30));
    }

    #[test]
    fn a_failed_invitation_purge_counts_nothing() {
        let mut repo = MockConversationMemberRepository::new();
        repo.expect_delete_pending_before()
            .returning(|_| Box::pin(async { Err(RepoError::new(RepoErrorKind::Internal)) }));
        let (count, got) = recorded(|| block_on(purge_expired_conversation_invites(&repo)));
        assert_eq!(count, None);
        assert_eq!(got.counter(CONVERSATION_INVITES_EXPIRED, &[]), 0);
    }

    #[test]
    fn a_failed_workspace_state_purge_counts_nothing() {
        let mut repo = MockWorkspaceStateRepository::new();
        repo.expect_delete_expired()
            .returning(|| Box::pin(async { Err(RepoError::new(RepoErrorKind::Internal)) }));
        let (count, got) = recorded(|| block_on(purge_expired_workspace_state(&repo)));
        assert_eq!(count, None);
        assert_eq!(got.counter(WORKSPACE_STATE_PURGED, &[]), 0);
    }

    /// Whether `cutoff` lies `age` before now, within a minute.
    fn is_ago(cutoff: chrono::DateTime<chrono::Utc>, age: chrono::Duration) -> bool {
        let ago = chrono::Utc::now() - cutoff;
        ago >= age && ago < age + chrono::Duration::minutes(1)
    }

    #[test]
    fn the_identity_purge_deletes_those_fetched_30_days_ago_and_counts_them() {
        let mut repo = MockRelayRepository::new();
        repo.expect_purge_identities()
            .withf(|cutoff| is_ago(*cutoff, REMOTE_IDENTITY_RETENTION))
            .times(1)
            .returning(|_| Box::pin(async { Ok(6) }));
        let (count, got) = recorded(|| block_on(purge_remote_identities(&repo)));
        assert_eq!(count, Some(6));
        assert_eq!(got.counter(REMOTE_IDENTITIES_PURGED, &[]), 6);
        assert_eq!(REMOTE_IDENTITY_RETENTION, chrono::Duration::days(30));
    }

    #[test]
    fn a_failed_identity_purge_counts_nothing() {
        let mut repo = MockRelayRepository::new();
        repo.expect_purge_identities()
            .returning(|_| Box::pin(async { Err(RepoError::new(RepoErrorKind::Internal)) }));
        let (count, got) = recorded(|| block_on(purge_remote_identities(&repo)));
        assert_eq!(count, None);
        assert_eq!(got.counter(REMOTE_IDENTITIES_PURGED, &[]), 0);
    }

    #[test]
    fn the_pin_purge_forgets_those_idle_90_days_keeps_the_listed_and_counts_them() {
        let mut repo = MockPeerServerRepository::new();
        repo.expect_forget_idle()
            .withf(|cutoff, kept| {
                is_ago(*cutoff, PEER_PIN_IDLE) && kept == ["rims1_kept".to_string()]
            })
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(vec!["rims1_a".into(), "rims1_b".into()]) }));
        let kept = vec!["rims1_kept".to_string()];
        let (count, got) = recorded(|| block_on(forget_idle_peers(&repo, &kept)));
        assert_eq!(count, Some(2));
        assert_eq!(got.counter(PEER_PINS_FORGOTTEN, &[]), 2);
        assert_eq!(PEER_PIN_IDLE, chrono::Duration::days(90));
    }

    #[test]
    fn a_failed_pin_purge_counts_nothing() {
        let mut repo = MockPeerServerRepository::new();
        repo.expect_forget_idle()
            .returning(|_, _| Box::pin(async { Err(RepoError::new(RepoErrorKind::Internal)) }));
        let (count, got) = recorded(|| block_on(forget_idle_peers(&repo, &[])));
        assert_eq!(count, None);
        assert_eq!(got.counter(PEER_PINS_FORGOTTEN, &[]), 0);
    }

    #[test]
    fn the_session_purge_deletes_those_ended_by_now_and_counts_them() {
        let mut repo = MockSessionRepository::new();
        repo.expect_delete_ended()
            .withf(|now| is_ago(*now, chrono::Duration::zero()))
            .times(1)
            .returning(|_| Ok(5));
        let (count, got) = recorded(|| block_on(purge_ended_sessions(&repo)));
        assert_eq!(count, Some(5));
        assert_eq!(got.counter(SESSIONS_PURGED, &[]), 5);
    }

    #[test]
    fn the_project_purge_removes_deletions_older_than_90_days_and_counts_them() {
        let mut repo = MockProjectRepository::new();
        repo.expect_purge_deleted_before()
            .withf(|before| is_ago(*before, DELETED_PROJECT_RETENTION))
            .times(1)
            .returning(|_| Box::pin(async { Ok(3) }));
        let (count, got) = recorded(|| block_on(purge_deleted_projects(&repo)));
        assert_eq!(count, Some(3));
        assert_eq!(got.counter(DELETED_PROJECTS_PURGED, &[]), 3);
        assert_eq!(DELETED_PROJECT_RETENTION, chrono::Duration::days(90));
    }

    #[test]
    fn a_failed_project_purge_counts_nothing() {
        let mut repo = MockProjectRepository::new();
        repo.expect_purge_deleted_before()
            .returning(|_| Box::pin(async { Err(RepoError::new(RepoErrorKind::Internal)) }));
        let (count, got) = recorded(|| block_on(purge_deleted_projects(&repo)));
        assert_eq!(count, None);
        assert_eq!(got.counter(DELETED_PROJECTS_PURGED, &[]), 0);
    }

    #[test]
    fn a_failed_session_purge_counts_nothing() {
        let mut repo = MockSessionRepository::new();
        repo.expect_delete_ended()
            .returning(|_| Err(RepoError::new(RepoErrorKind::Internal)));
        let (count, got) = recorded(|| block_on(purge_ended_sessions(&repo)));
        assert_eq!(count, None);
        assert_eq!(got.counter(SESSIONS_PURGED, &[]), 0);
    }

    #[tokio::test]
    async fn the_account_purge_runs_for_real_and_returns_the_run() {
        let mut service = MockAccountDeletionService::new();
        service
            .expect_purge_due()
            .withf(|_, dry_run| !dry_run)
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(PurgeRunDto::default()) }));
        assert_eq!(
            purge_deleted_accounts(&service).await,
            Some(PurgeRunDto::default())
        );
    }

    #[tokio::test]
    async fn a_failed_account_purge_run_returns_nothing() {
        let mut service = MockAccountDeletionService::new();
        service
            .expect_purge_due()
            .returning(|_, _| Box::pin(async { Err(ServiceError::Unavailable) }));
        assert_eq!(purge_deleted_accounts(&service).await, None);
    }

    #[tokio::test]
    async fn a_job_stops_on_shutdown_before_its_first_run() {
        let (tx, rx) = watch::channel(false);
        let mut repo = MockWorkspaceStateRepository::new();
        repo.expect_delete_expired().never();
        let task = tokio::spawn(run_workspace_state_purge(Arc::new(repo), rx));
        tx.send(true).expect("send");
        tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("stopped")
            .expect("joined");
    }
}
