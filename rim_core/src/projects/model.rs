//! A person's projects as their home server keeps them, so they sync between the person's
//! devices.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::model_id;
use crate::user::model::UserId;

model_id!(ProjectId);

/// The part of a project that syncs between devices: its id, name, places and links.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    /// The project's name, trimmed.
    pub name: String,
    /// The workspaces the project holds, keyed by workspace id.
    pub places: BTreeMap<Uuid, ProjectPlace>,
    /// Links the person keeps with the project.
    pub links: Vec<ProjectLink>,
}

impl Project {
    /// The places as JSON: an object keyed by workspace id, each
    /// `{ "all": bool, "channelIds": [id] }`.
    pub fn places_json(&self) -> serde_json::Value {
        serde_json::Value::Object(
            self.places
                .iter()
                .map(|(workspace_id, place)| {
                    (
                        workspace_id.to_string(),
                        serde_json::json!({
                            "all": place.all,
                            "channelIds": place
                                .channel_ids
                                .iter()
                                .map(Uuid::to_string)
                                .collect::<Vec<_>>(),
                        }),
                    )
                })
                .collect(),
        )
    }
}

/// Leaves out the name, places and links, so a log line or a panic message never carries them.
impl std::fmt::Debug for Project {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Project")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

/// One workspace a project holds: all of it, or the channels listed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectPlace {
    /// The whole workspace, every channel the person can see in it; `channel_ids` is then empty.
    pub all: bool,
    /// The channels the project holds in the workspace, when it doesn't hold all of it.
    pub channel_ids: Vec<Uuid>,
}

/// A link kept with a project.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectLink {
    /// What the link is called, trimmed.
    pub label: String,
    /// An absolute `http` or `https` URL.
    pub url: String,
}

/// Leaves out the label and URL, so a log line or a panic message never carries them.
impl std::fmt::Debug for ProjectLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectLink").finish_non_exhaustive()
    }
}

/// A project as stored for a person: its content, or `None` once it was deleted.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredProject {
    pub user_id: UserId,
    pub project_id: ProjectId,
    /// The project, `None` when it was deleted.
    pub project: Option<Project>,
    /// When the person made the edit or deleted the project, as their client said, never later
    /// than the server's clock when it was stored.
    pub edited_at: DateTime<Utc>,
    /// When the server stored it.
    pub updated_at: DateTime<Utc>,
}

impl StoredProject {
    /// Whether the project was deleted.
    pub fn deleted(&self) -> bool {
        self.project.is_none()
    }
}

/// How many projects a person may keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectLimits {
    /// The most projects not deleted. Checked when a save makes a project live: one not stored,
    /// or one stored as deleted.
    pub live: u64,
    /// The most rows, deleted projects included. Checked when a save or a deletion adds a row.
    pub rows: u64,
}

/// What a save or a deletion did.
#[derive(Debug, Clone, PartialEq)]
pub enum ProjectWrite {
    /// The edit was stored; the row as it is now.
    Stored(StoredProject),
    /// The stored row has a later `edited_at` and was kept; that row.
    Kept(StoredProject),
    /// The save would make a project live while the person already has [`ProjectLimits::live`]
    /// live projects.
    TooManyLive,
    /// The save or deletion would add a row while the person already has
    /// [`ProjectLimits::rows`] rows.
    TooManyRows,
}
