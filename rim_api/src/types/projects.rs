use async_graphql::{ID, InputObject, SimpleObject};
use chrono::{DateTime, Utc};
use rim_services::projects::dto::{ProjectDto, ProjectSavedDto};

/// One of the signed-in person's projects, kept on their home server so it syncs between their
/// devices. A deleted one keeps its id and `editedAt` with no name, places or links, so a device
/// removes it.
#[derive(SimpleObject, Clone)]
pub struct Project {
    /// The project's id, a UUID the client made.
    pub id: ID,
    /// The project's name, 1 to 80 characters; null when it was deleted.
    pub name: Option<String>,
    /// The workspaces it holds, keyed by workspace id: `{ "<id>": { "all": Boolean,
    /// "channelIds": [ID] } }`; null when it was deleted.
    pub places: Option<async_graphql::Json<serde_json::Value>>,
    /// Its links; null when it was deleted.
    pub links: Option<Vec<ProjectLink>>,
    /// When the person made the edit or deleted it, never later than the server's clock when it
    /// was stored.
    pub edited_at: DateTime<Utc>,
    /// Whether it was deleted.
    pub deleted: bool,
}

impl From<ProjectDto> for Project {
    fn from(value: ProjectDto) -> Self {
        Self {
            id: ID(value.id.to_string()),
            name: value.name,
            places: value.places.map(async_graphql::Json),
            links: value
                .links
                .map(|links| links.into_iter().map(Into::into).collect()),
            edited_at: value.edited_at,
            deleted: value.deleted,
        }
    }
}

/// A link kept with a project.
#[derive(SimpleObject, Clone)]
pub struct ProjectLink {
    /// What the link is called, 1 to 80 characters.
    pub label: String,
    /// An absolute `http` or `https` URL.
    pub url: String,
}

impl From<rim_core::projects::model::ProjectLink> for ProjectLink {
    fn from(value: rim_core::projects::model::ProjectLink) -> Self {
        Self {
            label: value.label,
            url: value.url,
        }
    }
}

/// A project to save: its id, name, places and links.
#[derive(InputObject, Clone)]
pub struct ProjectInput {
    /// The project's id, a UUID the client made.
    pub id: ID,
    /// The project's name, 1 to 80 characters after trimming, with no control characters.
    pub name: String,
    /// The workspaces it holds, at most 50, keyed by workspace id: `{ "<id>": { "all": Boolean,
    /// "channelIds": [ID] } }`, at most 200 channels each and none when `all` is true.
    pub places: async_graphql::Json<serde_json::Value>,
    /// Its links, at most 20.
    pub links: Vec<ProjectLinkInput>,
}

/// A link to keep with a project.
#[derive(InputObject, Clone)]
pub struct ProjectLinkInput {
    /// What the link is called, 1 to 80 characters after trimming, with no control characters.
    pub label: String,
    /// An absolute `http` or `https` URL of at most 2048 characters.
    pub url: String,
}

/// The answer to `projects`.
#[derive(SimpleObject, Clone)]
pub struct ProjectsAnswer {
    /// Every project stored for the person, deleted ones included.
    pub projects: Vec<Project>,
}

/// The answer to `saveProject` and `deleteProject`.
#[derive(SimpleObject, Clone)]
pub struct SaveProjectAnswer {
    /// True when the change sent was stored; false when the stored project had a later
    /// `editedAt` and is returned instead.
    pub stored: bool,
    /// The project just stored, or the stored one that was kept.
    pub project: Project,
}

impl From<ProjectSavedDto> for SaveProjectAnswer {
    fn from(value: ProjectSavedDto) -> Self {
        Self {
            stored: value.stored,
            project: value.project.into(),
        }
    }
}
