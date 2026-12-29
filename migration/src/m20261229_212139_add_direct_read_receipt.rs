use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::ConnectionTrait;

/// `direct_read_receipt`: how far each member of a direct conversation has told the other member
/// they have read. `user_dm_setting.read_receipts`: whether the person sends and sees read
/// receipts; null until they answered.
///
/// The account purge deletes the rows, since it keeps the user row as a tombstone; the cascade
/// covers a user row that is deleted outright.
#[derive(DeriveMigrationName)]
pub struct Migration;

const UP_SQL: &[&str] = &[
    r#"CREATE TABLE direct_read_receipt (
    user_id uuid NOT NULL REFERENCES "user" ON DELETE CASCADE,
    conversation_id uuid NOT NULL REFERENCES conversation ON DELETE CASCADE,
    read_up_to timestamptz NOT NULL,
    PRIMARY KEY (user_id, conversation_id)
)"#,
    "CREATE INDEX idx_direct_read_receipt_conversation ON direct_read_receipt (conversation_id)",
    "ALTER TABLE user_dm_setting ADD COLUMN read_receipts boolean NULL",
];

const DOWN_SQL: &[&str] = &[
    "ALTER TABLE user_dm_setting DROP COLUMN read_receipts",
    "DROP TABLE direct_read_receipt",
];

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
