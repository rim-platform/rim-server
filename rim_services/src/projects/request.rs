use chrono::{DateTime, Utc};
use rim_core::projects::model::{ProjectId, ProjectLink};

use crate::Actor;

/// Save one of the caller's projects, edited at `edited_at` on their device.
#[derive(Clone)]
pub struct SaveProjectCmd {
    pub actor: Actor,
    pub id: ProjectId,
    /// The name as the client sent it.
    pub name: String,
    /// The places as the client sent them: an object keyed by workspace id.
    pub places: serde_json::Value,
    /// The links as the client sent them.
    pub links: Vec<ProjectLink>,
    /// When the person made the edit, as their client says.
    pub edited_at: DateTime<Utc>,
}

/// Leaves out the name, places and links, so a log line or a panic message never carries them.
impl std::fmt::Debug for SaveProjectCmd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaveProjectCmd")
            .field("actor", &self.actor)
            .field("id", &self.id)
            .field("edited_at", &self.edited_at)
            .finish_non_exhaustive()
    }
}

/// Delete one of the caller's projects, deleted at `edited_at` on their device.
#[derive(Debug, Clone)]
pub struct DeleteProjectCmd {
    pub actor: Actor,
    pub id: ProjectId,
    /// When the person deleted it, as their client says.
    pub edited_at: DateTime<Utc>,
}
