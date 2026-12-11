use async_trait::async_trait;
use chrono::{DateTime, Utc};
#[cfg(any(test, feature = "mocks"))]
use mockall::automock;

use crate::host::model::UserKind;
use crate::projects::model::{Project, ProjectId, ProjectLimits, ProjectWrite, StoredProject};
use crate::repository::error::RepoResult;
use crate::user::model::UserId;

/// Stored projects, one row per project of a person, deleted ones included until they are
/// purged.
#[async_trait]
#[cfg_attr(any(test, feature = "mocks"), automock)]
pub trait ProjectRepository: Send + Sync {
    /// What the `user` row of `user_id` is, or `None` when there is no such row.
    async fn account_kind(&self, user_id: UserId) -> RepoResult<Option<UserKind>>;

    /// Every project stored for the person, deleted ones included, by project id.
    async fn list(&self, user_id: UserId) -> RepoResult<Vec<StoredProject>>;

    /// Store `project` (`None` deletes it) with `edited_at` unless the stored row's `edited_at`
    /// is later, in one transaction that holds the person's other saves back. A save that makes
    /// a project live past `limits.live` is refused with [`ProjectWrite::TooManyLive`], and one
    /// that adds a row past `limits.rows` with [`ProjectWrite::TooManyRows`]; changing a live
    /// project or deleting a stored one is never refused.
    async fn save_unless_newer(
        &self,
        user_id: UserId,
        project_id: ProjectId,
        project: Option<Project>,
        edited_at: DateTime<Utc>,
        limits: ProjectLimits,
    ) -> RepoResult<ProjectWrite>;

    /// Delete the rows of projects deleted before `before`, as the server stored the deletion.
    /// Returns how many.
    async fn purge_deleted_before(&self, before: DateTime<Utc>) -> RepoResult<u64>;
}
