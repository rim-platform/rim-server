use std::sync::Arc;

use async_graphql::*;
use chrono::{DateTime, Utc};
use rim_core::projects::model::{ProjectId, ProjectLink};
use rim_services::projects::request::{DeleteProjectCmd, SaveProjectCmd};
use rim_services::projects::service::ProjectService;
use rim_services::{Actor, ServiceError};

use crate::auth_context::require_actor;
use crate::errors::map_service_error;
use crate::types::{ProjectInput, SaveProjectAnswer};

/// A project's id as the client sent it; `VALIDATION` when it is not a UUID.
fn project_id(id: &ID) -> Result<ProjectId> {
    uuid::Uuid::parse_str(id.as_str())
        .map(Into::into)
        .map_err(|_| {
            map_service_error(ServiceError::Validation(
                "A project's id must be a UUID".to_string(),
            ))
        })
}

#[derive(Default)]
pub(crate) struct ProjectMutations;

#[Object]
impl ProjectMutations {
    /// Save one of the signed-in person's projects, edited at `editedAt` on their device. The
    /// stored project is kept instead when its `editedAt` is later, a deleted one included, an
    /// `editedAt` later than the server's clock counting as the clock; `stored` says which.
    /// `VALIDATION` names the check a project fails, and refuses a new project past the limit;
    /// `FORBIDDEN` for a person from another server.
    async fn save_project(
        &self,
        ctx: &Context<'_>,
        project: ProjectInput,
        edited_at: DateTime<Utc>,
    ) -> Result<SaveProjectAnswer> {
        let actor = require_actor(ctx)?;
        let svc = ctx.data::<Arc<dyn ProjectService>>()?;
        let id = project_id(&project.id)?;
        svc.save_project(SaveProjectCmd {
            actor: Actor::new(actor),
            id,
            name: project.name,
            places: project.places.0,
            links: project
                .links
                .into_iter()
                .map(|link| ProjectLink {
                    label: link.label,
                    url: link.url,
                })
                .collect(),
            edited_at,
        })
        .await
        .map(Into::into)
        .map_err(map_service_error)
    }

    /// Delete one of the signed-in person's projects, deleted at `editedAt` on their device, by
    /// the same rule as `saveProject`: the deletion is kept until an edit made later replaces
    /// it. `FORBIDDEN` for a person from another server.
    async fn delete_project(
        &self,
        ctx: &Context<'_>,
        id: ID,
        edited_at: DateTime<Utc>,
    ) -> Result<SaveProjectAnswer> {
        let actor = require_actor(ctx)?;
        let svc = ctx.data::<Arc<dyn ProjectService>>()?;
        let id = project_id(&id)?;
        svc.delete_project(DeleteProjectCmd {
            actor: Actor::new(actor),
            id,
            edited_at,
        })
        .await
        .map(Into::into)
        .map_err(map_service_error)
    }
}
