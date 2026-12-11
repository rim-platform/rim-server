use chrono::{DateTime, Utc};
use rim_core::projects::model::{ProjectId, ProjectLink, StoredProject};

/// A stored project, as the API returns it. A deleted one has no name, places or links.
#[derive(Clone, PartialEq)]
pub struct ProjectDto {
    pub id: ProjectId,
    /// The project's name; `None` when it was deleted.
    pub name: Option<String>,
    /// The workspaces it holds, `{ "<workspace id>": { "all", "channelIds" } }`; `None` when it
    /// was deleted.
    pub places: Option<serde_json::Value>,
    /// Its links; `None` when it was deleted.
    pub links: Option<Vec<ProjectLink>>,
    /// When the person made the edit or deleted it, never later than the server's clock when it
    /// was stored.
    pub edited_at: DateTime<Utc>,
    /// Whether it was deleted.
    pub deleted: bool,
}

/// Leaves out the name, places and links, so a log line or a panic message never carries them.
impl std::fmt::Debug for ProjectDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectDto")
            .field("id", &self.id)
            .field("edited_at", &self.edited_at)
            .field("deleted", &self.deleted)
            .finish_non_exhaustive()
    }
}

impl From<StoredProject> for ProjectDto {
    fn from(value: StoredProject) -> Self {
        let places = value.project.as_ref().map(|p| p.places_json());
        let deleted = value.deleted();
        let (name, links) = match value.project {
            Some(project) => (Some(project.name), Some(project.links)),
            None => (None, None),
        };
        Self {
            id: value.project_id,
            name,
            places,
            links,
            edited_at: value.edited_at,
            deleted,
        }
    }
}

/// The answer to a save or a deletion: whether the change sent was stored, and the project now
/// stored.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSavedDto {
    /// True when the change sent was stored; false when the stored project had a later
    /// `edited_at` and is returned instead.
    pub stored: bool,
    /// The project just stored, or the stored one that was kept.
    pub project: ProjectDto,
}
