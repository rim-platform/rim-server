use async_trait::async_trait;
#[cfg(any(test, feature = "mocks"))]
use mockall::automock;

use crate::projects::dto::{ProjectDto, ProjectSavedDto};
use crate::projects::request::{DeleteProjectCmd, SaveProjectCmd};
use crate::{Actor, ServiceResult};

/// The signed-in person's projects, kept on their home server so they sync between devices.
#[async_trait]
#[cfg_attr(any(test, feature = "mocks"), automock)]
pub trait ProjectService: Send + Sync {
    /// Every project stored for the caller, deleted ones included so a device removes them.
    ///
    /// # Errors
    ///
    /// `Forbidden` for a person from another server or a bot.
    async fn projects(&self, actor: Actor) -> ServiceResult<Vec<ProjectDto>>;

    /// Store one of the caller's projects unless the stored one has a later `edited_at`, an
    /// `edited_at` later than the server's clock counting as the clock.
    ///
    /// # Errors
    ///
    /// `Validation` naming the check a project fails, or when the save would make a project live
    /// past the limit of live projects or add a row past the limit of rows; `Forbidden` for a
    /// person from another server or a bot.
    async fn save_project(&self, cmd: SaveProjectCmd) -> ServiceResult<ProjectSavedDto>;

    /// Mark one of the caller's projects deleted, by the same rule as a save.
    ///
    /// # Errors
    ///
    /// `Validation` when the project is not stored and the deletion would add a row past the
    /// limit of rows; `Forbidden` for a person from another server or a bot.
    async fn delete_project(&self, cmd: DeleteProjectCmd) -> ServiceResult<ProjectSavedDto>;
}
