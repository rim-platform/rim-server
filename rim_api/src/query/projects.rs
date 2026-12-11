use std::sync::Arc;

use async_graphql::*;
use rim_services::Actor;
use rim_services::projects::service::ProjectService;

use crate::auth_context::require_actor;
use crate::errors::map_service_error;
use crate::types::ProjectsAnswer;

#[derive(Default)]
pub(crate) struct ProjectQueries;

#[Object]
impl ProjectQueries {
    /// The signed-in person's projects, deleted ones included so a device removes them.
    /// `FORBIDDEN` for a person from another server, whose projects live at their own server.
    async fn projects(&self, ctx: &Context<'_>) -> Result<ProjectsAnswer> {
        let actor = require_actor(ctx)?;
        let svc = ctx.data::<Arc<dyn ProjectService>>()?;
        svc.projects(Actor::new(actor))
            .await
            .map(|projects| ProjectsAnswer {
                projects: projects.into_iter().map(Into::into).collect(),
            })
            .map_err(map_service_error)
    }
}
