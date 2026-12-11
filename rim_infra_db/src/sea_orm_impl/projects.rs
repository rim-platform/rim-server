use async_trait::async_trait;
use chrono::{DateTime, Utc};
use entity::{person_project, user};
use rim_core::host::model::UserKind;
use rim_core::projects::model::{Project, ProjectId, ProjectLimits, ProjectWrite, StoredProject};
use rim_core::projects::repository::ProjectRepository;
use rim_core::repository::error::{RepoError, RepoErrorKind, RepoResult};
use rim_core::user::model::UserId;
use sea_orm::prelude::{DateTimeWithTimeZone, Uuid};
use sea_orm::{
    ColumnTrait, ConnectionTrait, DbBackend, DbErr, EntityTrait, QueryFilter, QueryOrder,
    QuerySelect, Statement, TransactionError,
};

use crate::DbHandle;
use crate::error::map_db_err;

pub struct SeaOrmProjectRepository {
    db: DbHandle,
}

impl SeaOrmProjectRepository {
    pub fn new(db: DbHandle) -> Self {
        Self { db }
    }
}

/// The columns every query here returns, in the entity's order.
const COLUMNS: &str = "user_id, project_id, project, deleted, edited_at, updated_at";

/// The row as the domain model. A stored project that no longer reads as one is `InvalidData`;
/// the error carries no part of it.
fn to_domain(model: person_project::Model) -> RepoResult<StoredProject> {
    let project = match model.project {
        Some(json) if !model.deleted => {
            Some(serde_json::from_value::<Project>(json).map_err(|_| {
                RepoError::with_message(
                    RepoErrorKind::InvalidData,
                    "a stored project is unreadable",
                )
            })?)
        }
        _ => None,
    };
    Ok(StoredProject {
        user_id: model.user_id.into(),
        project_id: model.project_id.into(),
        project,
        edited_at: model.edited_at.into(),
        updated_at: model.updated_at.into(),
    })
}

fn statement(sql: &str, values: Vec<sea_orm::Value>) -> Statement {
    Statement::from_sql_and_values(DbBackend::Postgres, sql, values)
}

/// What the transaction of a save found, before it is read as the domain model.
enum RawWrite {
    Stored(person_project::Model),
    Kept(person_project::Model),
    TooManyLive,
    TooManyRows,
}

/// How many of the person's rows match `filter`, inside the transaction.
async fn count_rows(
    txn: &sea_orm::DatabaseTransaction,
    user: Uuid,
    filter: &str,
) -> Result<i64, DbErr> {
    Ok(txn
        .query_one_raw(statement(
            &format!("SELECT count(*) AS n FROM person_project WHERE user_id = $1{filter}"),
            vec![user.into()],
        ))
        .await?
        .map(|row| row.try_get::<i64>("", "n"))
        .transpose()?
        .unwrap_or(0))
}

#[async_trait]
impl ProjectRepository for SeaOrmProjectRepository {
    async fn account_kind(&self, user_id: UserId) -> RepoResult<Option<UserKind>> {
        let kind: Option<String> = user::Entity::find_by_id(Uuid::from(user_id))
            .select_only()
            .column(user::Column::Kind)
            .into_tuple()
            .one(&self.db)
            .await
            .map_err(map_db_err)?;
        Ok(kind.as_deref().and_then(UserKind::parse))
    }

    async fn list(&self, user_id: UserId) -> RepoResult<Vec<StoredProject>> {
        person_project::Entity::find()
            .filter(person_project::Column::UserId.eq(Uuid::from(user_id)))
            .order_by_asc(person_project::Column::ProjectId)
            .all(&self.db)
            .await
            .map_err(map_db_err)?
            .into_iter()
            .map(to_domain)
            .collect()
    }

    async fn save_unless_newer(
        &self,
        user_id: UserId,
        project_id: ProjectId,
        project: Option<Project>,
        edited_at: DateTime<Utc>,
        limits: ProjectLimits,
    ) -> RepoResult<ProjectWrite> {
        let user: Uuid = user_id.into();
        let id: Uuid = project_id.into();
        let deleted = project.is_none();
        let json = project
            .map(|p| serde_json::to_value(&p))
            .transpose()
            .map_err(|_| {
                RepoError::with_message(RepoErrorKind::InvalidData, "a project is unwritable")
            })?;
        let edited_at: DateTimeWithTimeZone = edited_at.into();
        let max_live = i64::try_from(limits.live).unwrap_or(i64::MAX);
        let max_rows = i64::try_from(limits.rows).unwrap_or(i64::MAX);
        let raw = self
            .db
            .transaction::<_, RawWrite, DbErr>(move |txn| {
                Box::pin(async move {
                    txn.execute_raw(statement(
                        "SELECT pg_advisory_xact_lock(hashtextextended('person_project.' || $1::text, 0))",
                        vec![user.into()],
                    ))
                    .await?;
                    let stored = person_project::Entity::find()
                        .from_raw_sql(statement(
                            &format!(
                                "SELECT {COLUMNS} FROM person_project \
                                 WHERE user_id = $1 AND project_id = $2"
                            ),
                            vec![user.into(), id.into()],
                        ))
                        .one(txn)
                        .await?;
                    if let Some(row) = &stored
                        && row.edited_at > edited_at
                    {
                        return Ok(RawWrite::Kept(row.clone()));
                    }
                    let makes_live = !deleted && stored.as_ref().is_none_or(|row| row.deleted);
                    if makes_live && count_rows(txn, user, " AND NOT deleted").await? >= max_live {
                        return Ok(RawWrite::TooManyLive);
                    }
                    if stored.is_none() && count_rows(txn, user, "").await? >= max_rows {
                        return Ok(RawWrite::TooManyRows);
                    }
                    let row = person_project::Entity::find()
                        .from_raw_sql(statement(
                            &format!(
                                "INSERT INTO person_project \
                                     (user_id, project_id, project, deleted, edited_at, updated_at) \
                                 VALUES ($1, $2, $3, $4, $5, now()) \
                                 ON CONFLICT (user_id, project_id) DO UPDATE \
                                 SET project = EXCLUDED.project, \
                                     deleted = EXCLUDED.deleted, \
                                     edited_at = EXCLUDED.edited_at, \
                                     updated_at = EXCLUDED.updated_at \
                                 RETURNING {COLUMNS}"
                            ),
                            vec![
                                user.into(),
                                id.into(),
                                json.into(),
                                deleted.into(),
                                edited_at.into(),
                            ],
                        ))
                        .one(txn)
                        .await?
                        .ok_or(DbErr::RecordNotInserted)?;
                    Ok(RawWrite::Stored(row))
                })
            })
            .await
            .map_err(|e| match e {
                TransactionError::Connection(e) | TransactionError::Transaction(e) => map_db_err(e),
            })?;
        Ok(match raw {
            RawWrite::Stored(row) => ProjectWrite::Stored(to_domain(row)?),
            RawWrite::Kept(row) => ProjectWrite::Kept(to_domain(row)?),
            RawWrite::TooManyLive => ProjectWrite::TooManyLive,
            RawWrite::TooManyRows => ProjectWrite::TooManyRows,
        })
    }

    async fn purge_deleted_before(&self, before: DateTime<Utc>) -> RepoResult<u64> {
        let result = self
            .db
            .execute_raw(statement(
                "DELETE FROM person_project WHERE deleted AND updated_at < $1",
                vec![DateTimeWithTimeZone::from(before).into()],
            ))
            .await
            .map_err(map_db_err)?;
        Ok(result.rows_affected())
    }
}
