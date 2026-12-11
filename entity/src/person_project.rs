use sea_orm::entity::prelude::*;

/// One of a person's projects: its id, name, places and links as JSON, or null once deleted.
#[derive(Clone, PartialEq, DeriveEntityModel, Eq)]
#[sea_orm(table_name = "person_project")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub user_id: Uuid,
    #[sea_orm(primary_key, auto_increment = false)]
    pub project_id: Uuid,
    #[sea_orm(column_type = "JsonBinary", nullable)]
    pub project: Option<Json>,
    pub deleted: bool,
    pub edited_at: DateTimeWithTimeZone,
    pub updated_at: DateTimeWithTimeZone,
}

/// Leaves out the project, so a log line or a panic message never carries its name, places or
/// links.
impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("user_id", &self.user_id)
            .field("project_id", &self.project_id)
            .field("deleted", &self.deleted)
            .field("edited_at", &self.edited_at)
            .field("updated_at", &self.updated_at)
            .finish_non_exhaustive()
    }
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::user::Entity",
        from = "Column::UserId",
        to = "super::user::Column::Id",
        on_update = "NoAction",
        on_delete = "Cascade"
    )]
    User,
}

impl Related<super::user::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::User.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
