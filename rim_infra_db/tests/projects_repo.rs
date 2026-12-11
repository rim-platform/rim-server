#![cfg(feature = "db-tests")]

mod support;

use std::collections::BTreeMap;
use std::sync::Arc;

use chrono::{DateTime, Duration, DurationRound, Utc};
use migration::{Migrator, MigratorTrait};
use rim_core::account_deletion::repository::AccountDeletionRepository;
use rim_core::host::model::UserKind;
use rim_core::projects::model::{Project, ProjectId, ProjectLink, ProjectPlace, ProjectWrite};
use rim_core::projects::repository::ProjectRepository;
use rim_core::user::model::UserId;
use rim_infra_db::sea_orm_impl::account_deletion::SeaOrmAccountDeletionRepository;
use rim_infra_db::sea_orm_impl::projects::SeaOrmProjectRepository;
use sea_orm::prelude::Uuid;
use sea_orm::{ConnectionTrait, DbBackend, Statement};

const MIGRATION_NAME: &str = "m20261211_131513_create_person_project";
const LIMIT: u64 = 100;

fn repo(ctx: &support::TestCtx) -> SeaOrmProjectRepository {
    SeaOrmProjectRepository::new(ctx.db.clone())
}

fn project(id: ProjectId, name: &str) -> Project {
    Project {
        id,
        name: name.to_string(),
        places: BTreeMap::from([(
            Uuid::from_u128(1),
            ProjectPlace {
                all: false,
                channel_ids: vec![Uuid::from_u128(2)],
            },
        )]),
        links: vec![ProjectLink {
            label: "Board".to_string(),
            url: "https://example.com/board".to_string(),
        }],
    }
}

/// A time Postgres stores without losing precision.
fn at(minutes_ago: i64) -> DateTime<Utc> {
    (Utc::now() - Duration::minutes(minutes_ago))
        .duration_trunc(Duration::microseconds(1))
        .unwrap()
}

async fn sql(ctx: &support::TestCtx, statement: &str) {
    ctx.db
        .execute_raw(Statement::from_string(DbBackend::Postgres, statement))
        .await
        .unwrap();
}

async fn save(
    repo: &SeaOrmProjectRepository,
    user_id: UserId,
    id: ProjectId,
    project: Option<Project>,
    edited_at: DateTime<Utc>,
) -> ProjectWrite {
    repo.save_unless_newer(user_id, id, project, edited_at, LIMIT)
        .await
        .unwrap()
}

#[tokio::test]
async fn nothing_is_stored_until_a_save() {
    let ctx = support::TestCtx::new().await;
    let ada = ctx.create_user("ada").await;
    assert!(repo(&ctx).list(ada.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_newer_or_equal_edit_replaces_the_project_and_an_older_one_does_not() {
    let ctx = support::TestCtx::new().await;
    let ada = ctx.create_user("ada").await;
    let repo = repo(&ctx);
    let id = ProjectId::new();
    let (ten, eight, five) = (at(10), at(8), at(5));

    let ProjectWrite::Stored(first) =
        save(&repo, ada.id, id, Some(project(id, "first")), ten).await
    else {
        panic!("the first save is stored");
    };
    assert_eq!(first.project, Some(project(id, "first")));
    assert_eq!(first.edited_at, ten);

    let newer = project(id, "newer");
    let ProjectWrite::Stored(stored) = save(&repo, ada.id, id, Some(newer.clone()), five).await
    else {
        panic!("a newer edit is stored");
    };
    assert_eq!(stored.project, Some(newer.clone()));

    let ProjectWrite::Kept(kept) = save(&repo, ada.id, id, Some(project(id, "older")), eight).await
    else {
        panic!("an older edit keeps the stored project");
    };
    assert_eq!(kept.project, Some(newer.clone()));
    assert_eq!(kept.edited_at, five);

    let equal = project(id, "equal");
    let ProjectWrite::Stored(stored) = save(&repo, ada.id, id, Some(equal.clone()), five).await
    else {
        panic!("an edit made at the same time is stored");
    };
    assert_eq!(stored.project, Some(equal));
    assert_eq!(repo.list(ada.id).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_deletion_keeps_the_row_and_an_older_save_does_not_bring_it_back() {
    let ctx = support::TestCtx::new().await;
    let ada = ctx.create_user("ada").await;
    let repo = repo(&ctx);
    let id = ProjectId::new();
    save(&repo, ada.id, id, Some(project(id, "p")), at(10)).await;

    let ProjectWrite::Stored(deleted) = save(&repo, ada.id, id, None, at(5)).await else {
        panic!("the deletion is stored");
    };
    assert!(deleted.deleted());
    assert_eq!(deleted.project, None);

    let ProjectWrite::Kept(kept) = save(&repo, ada.id, id, Some(project(id, "old")), at(8)).await
    else {
        panic!("an older save keeps the deletion");
    };
    assert!(kept.deleted());
    let listed = repo.list(ada.id).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].deleted());

    let revived = project(id, "revived");
    let ProjectWrite::Stored(stored) = save(&repo, ada.id, id, Some(revived.clone()), at(1)).await
    else {
        panic!("a newer save revives it");
    };
    assert_eq!(stored.project, Some(revived));
}

#[tokio::test]
async fn a_new_project_past_the_limit_is_refused_and_deleted_ones_count() {
    let ctx = support::TestCtx::new().await;
    let ada = ctx.create_user("ada").await;
    let repo = repo(&ctx);
    let first = ProjectId::new();
    save(&repo, ada.id, first, Some(project(first, "first")), at(5)).await;
    let second = ProjectId::new();
    save(&repo, ada.id, second, None, at(5)).await;

    let id = ProjectId::new();
    assert_eq!(
        repo.save_unless_newer(ada.id, id, Some(project(id, "third")), at(1), 2)
            .await
            .unwrap(),
        ProjectWrite::Full
    );
    assert_eq!(
        repo.save_unless_newer(ada.id, id, None, at(1), 2)
            .await
            .unwrap(),
        ProjectWrite::Full
    );
    assert!(matches!(
        repo.save_unless_newer(ada.id, first, Some(project(first, "again")), at(1), 2)
            .await
            .unwrap(),
        ProjectWrite::Stored(_)
    ));
    assert!(matches!(
        repo.save_unless_newer(ada.id, second, Some(project(second, "back")), at(1), 2)
            .await
            .unwrap(),
        ProjectWrite::Stored(_)
    ));
    assert_eq!(repo.list(ada.id).await.unwrap().len(), 2);
}

#[tokio::test]
async fn saves_at_once_never_pass_the_limit_and_keep_the_later_edit() {
    let ctx = support::TestCtx::new().await;
    let ada = ctx.create_user("ada").await;
    let repo = Arc::new(repo(&ctx));
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let repo = Arc::clone(&repo);
            tokio::spawn(async move {
                let id = ProjectId::new();
                repo.save_unless_newer(ada.id, id, Some(project(id, "p")), at(1), 5)
                    .await
            })
        })
        .collect();
    let mut stored = 0;
    for task in tasks {
        if matches!(task.await.unwrap().unwrap(), ProjectWrite::Stored(_)) {
            stored += 1;
        }
    }
    assert_eq!(stored, 5);
    assert_eq!(repo.list(ada.id).await.unwrap().len(), 5);

    let id = ProjectId::new();
    for round in 0..10 {
        let (early, late) = (at(30 - round), at(10 - round));
        let a = tokio::spawn({
            let repo = Arc::clone(&repo);
            async move {
                repo.save_unless_newer(ada.id, id, Some(project(id, "late")), late, LIMIT)
                    .await
            }
        });
        let b = tokio::spawn({
            let repo = Arc::clone(&repo);
            async move {
                repo.save_unless_newer(ada.id, id, Some(project(id, "early")), early, LIMIT)
                    .await
            }
        });
        a.await.unwrap().expect("no error");
        b.await.unwrap().expect("no error");
        let listed = repo.list(ada.id).await.unwrap();
        let row = listed.iter().find(|p| p.project_id == id).expect("stored");
        assert_eq!(row.project.as_ref().unwrap().name, "late", "round {round}");
        assert_eq!(row.edited_at, late, "round {round}");
    }
}

#[tokio::test]
async fn each_person_has_their_own_projects() {
    let ctx = support::TestCtx::new().await;
    let ada = ctx.create_user("ada").await;
    let bob = ctx.create_user("bob").await;
    let repo = repo(&ctx);
    let id = ProjectId::new();
    save(&repo, ada.id, id, Some(project(id, "ada")), at(5)).await;
    assert!(repo.list(bob.id).await.unwrap().is_empty());
    let ProjectWrite::Stored(bobs) = save(&repo, bob.id, id, None, at(1)).await else {
        panic!("bob's row is his own");
    };
    assert!(bobs.deleted());
    let adas = repo.list(ada.id).await.unwrap();
    assert_eq!(adas.len(), 1);
    assert_eq!(adas[0].project.as_ref().unwrap().name, "ada");
}

#[tokio::test]
async fn the_purge_removes_only_deletions_stored_before_the_cutoff() {
    let ctx = support::TestCtx::new().await;
    let ada = ctx.create_user("ada").await;
    let repo = repo(&ctx);
    let (old, recent, live) = (ProjectId::new(), ProjectId::new(), ProjectId::new());
    save(&repo, ada.id, old, None, at(5)).await;
    save(&repo, ada.id, recent, None, at(5)).await;
    save(&repo, ada.id, live, Some(project(live, "live")), at(5)).await;
    sql(
        &ctx,
        &format!(
            "UPDATE person_project SET updated_at = now() - interval '91 days' \
             WHERE project_id IN ('{old}', '{live}')"
        ),
    )
    .await;
    sql(
        &ctx,
        &format!(
            "UPDATE person_project SET updated_at = now() - interval '89 days' \
             WHERE project_id = '{recent}'"
        ),
    )
    .await;

    assert_eq!(
        repo.purge_deleted_before(Utc::now() - Duration::days(90))
            .await
            .unwrap(),
        1
    );
    let left: Vec<ProjectId> = repo
        .list(ada.id)
        .await
        .unwrap()
        .into_iter()
        .map(|p| p.project_id)
        .collect();
    assert_eq!(left.len(), 2);
    assert!(left.contains(&recent) && left.contains(&live));
}

#[tokio::test]
async fn the_kind_of_account_is_read_from_its_user_row() {
    let ctx = support::TestCtx::new().await;
    let ada = ctx.create_user("ada").await;
    let remote = ctx.create_user("remote").await;
    sql(
        &ctx,
        &format!(
            r#"UPDATE "user" SET kind = 'remote' WHERE id = '{}'"#,
            remote.id
        ),
    )
    .await;
    let repo = repo(&ctx);
    assert_eq!(
        repo.account_kind(ada.id).await.unwrap(),
        Some(UserKind::Local)
    );
    assert_eq!(
        repo.account_kind(remote.id).await.unwrap(),
        Some(UserKind::Remote)
    );
    assert_eq!(repo.account_kind(UserId::new()).await.unwrap(), None);
}

#[tokio::test]
async fn the_account_purge_deletes_the_projects_and_deleting_the_user_row_cascades() {
    let ctx = support::TestCtx::new().await;
    let ada = ctx.create_user("ada").await;
    let bob = ctx.create_user("bob").await;
    let repo = repo(&ctx);
    let (a, b, c) = (ProjectId::new(), ProjectId::new(), ProjectId::new());
    save(&repo, ada.id, a, Some(project(a, "a")), at(1)).await;
    save(&repo, ada.id, b, None, at(1)).await;
    save(&repo, bob.id, c, Some(project(c, "c")), at(1)).await;

    let personal = SeaOrmAccountDeletionRepository::new(ctx.db.clone())
        .purge_personal_data(ada.id)
        .await
        .unwrap();
    assert!(personal.counts.contains(&("projects", 2)));
    assert!(repo.list(ada.id).await.unwrap().is_empty());
    assert_eq!(repo.list(bob.id).await.unwrap().len(), 1);

    ctx.db
        .execute_raw(Statement::from_sql_and_values(
            DbBackend::Postgres,
            r#"DELETE FROM "user" WHERE id = $1"#,
            [Uuid::from(bob.id).into()],
        ))
        .await
        .unwrap();
    assert!(repo.list(bob.id).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_row_is_deleted_exactly_when_it_holds_no_project() {
    let ctx = support::TestCtx::new().await;
    let ada = ctx.create_user("ada").await;
    let refused = ctx
        .db
        .execute_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "INSERT INTO person_project (user_id, project_id, project, deleted, edited_at) \
                 VALUES ('{}', '{}', NULL, false, now())",
                ada.id,
                Uuid::now_v7()
            ),
        ))
        .await
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("person_project_deleted_has_no_project"),
        "{refused}"
    );
}

#[tokio::test]
async fn the_migration_goes_down_and_up() {
    let ctx = support::TestCtx::new().await;
    let names: Vec<String> = Migrator::migrations()
        .iter()
        .map(|m| m.name().to_string())
        .collect();
    let index = names
        .iter()
        .position(|n| n == MIGRATION_NAME)
        .expect("the migration is registered");
    let steps = u32::try_from(names.len() - index).expect("step count fits u32");
    let ada = ctx.create_user("ada").await;
    let id = ProjectId::new();
    save(&repo(&ctx), ada.id, id, Some(project(id, "p")), at(1)).await;

    let conn = support::db_conn().await;
    support::roll_back(&conn, steps).await.unwrap();
    let gone = conn
        .execute_unprepared("SELECT 1 FROM person_project")
        .await
        .unwrap_err();
    assert!(gone.to_string().contains("person_project"), "{gone}");

    support::migrate_up(&conn).await.unwrap();
    assert!(repo(&ctx).list(ada.id).await.unwrap().is_empty());
    assert!(matches!(
        save(&repo(&ctx), ada.id, id, Some(project(id, "again")), at(1)).await,
        ProjectWrite::Stored(_)
    ));
}
