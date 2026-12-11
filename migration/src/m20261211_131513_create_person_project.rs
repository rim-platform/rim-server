use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::ConnectionTrait;

/// `person_project`: one person's projects, one row per project, with when the person made the
/// edit (`edited_at`) and when the server stored it (`updated_at`). A deleted project keeps its
/// row with `project` null and `deleted` true, so an older edit can't bring it back, until the
/// hourly purge removes it.
///
/// The account purge deletes the rows, since it keeps the user row as a tombstone; the cascade
/// covers a user row that is deleted outright. The previous release's server never reads the new
/// table.
#[derive(DeriveMigrationName)]
pub struct Migration;

const UP_SQL: &[&str] = &[
    r#"CREATE TABLE person_project (
    user_id uuid NOT NULL REFERENCES "user" (id) ON DELETE CASCADE,
    project_id uuid NOT NULL,
    project jsonb NULL,
    deleted boolean NOT NULL DEFAULT false,
    edited_at timestamptz NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, project_id),
    CONSTRAINT person_project_deleted_has_no_project CHECK ((project IS NULL) = deleted)
)"#,
    "CREATE INDEX person_project_deleted_updated_at ON person_project (updated_at) WHERE deleted",
];

const DOWN_SQL: &[&str] = &["DROP TABLE person_project"];

async fn run(manager: &SchemaManager<'_>, statements: &[&str]) -> Result<(), DbErr> {
    let db = manager.get_connection();
    for sql in statements {
        db.execute_unprepared(sql).await?;
    }
    Ok(())
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run(manager, UP_SQL).await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        run(manager, DOWN_SQL).await
    }
}
