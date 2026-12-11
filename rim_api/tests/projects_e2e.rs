//! A person's projects over a real database: saving, reading back, the newest edit kept,
//! deletion and revival, the limit, the checks, who is refused, the purge of an account and the
//! hourly purge of old deletions.
//!
//! Run with:
//! ```sh
//! cargo test -p rim_api --features e2e-tests --test projects_e2e -- --test-threads=1
//! ```
#![cfg(feature = "e2e-tests")]

mod support;

use chrono::{DateTime, Duration, Utc};
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{Value, json};
use uuid::Uuid;

use rim_infra_db::sea_orm_impl::projects::SeaOrmProjectRepository;
use rim_infra_services::scheduled_purges::{purge_deleted_accounts, purge_deleted_projects};
use rim_services::auth::dto::RegistrationMode;

use support::TestCtx;
use support::graphql::{
    Caller, anonymous_request, assert_each_refused, assert_each_refused_as, exec_err, exec_ok,
};

const READ: &str =
    "query { projects { projects { id name places links { label url } editedAt deleted } } }";

const SAVE: &str = r#"mutation($project: ProjectInput!, $editedAt: DateTime!) {
  saveProject(project: $project, editedAt: $editedAt) {
    stored project { id name places links { label url } editedAt deleted }
  }
}"#;

const DELETE: &str = r#"mutation($id: ID!, $editedAt: DateTime!) {
  deleteProject(id: $id, editedAt: $editedAt) {
    stored project { id name places links { label url } editedAt deleted }
  }
}"#;

const REQUEST_DELETION: &str = r#"mutation($u: String!) {
  requestAccountDeletion(input: { confirmUsername: $u }) { scheduledFor }
}"#;

const WORKSPACE: &str = "0193a5b0-0000-7000-8000-000000000001";
const CHANNEL: &str = "0193a5b0-0000-7000-8000-000000000002";

fn project(id: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "places": { WORKSPACE: { "all": false, "channelIds": [CHANNEL] } },
        "links": [{ "label": "Board", "url": "https://example.com/board" }],
    })
}

fn new_id() -> String {
    Uuid::now_v7().to_string()
}

fn save(who: &Caller, project: Value, edited_at: DateTime<Utc>) -> async_graphql::Request {
    who.request(
        SAVE,
        json!({ "project": project, "editedAt": edited_at.to_rfc3339() }),
    )
}

fn delete(who: &Caller, id: &str, edited_at: DateTime<Utc>) -> async_graphql::Request {
    who.request(
        DELETE,
        json!({ "id": id, "editedAt": edited_at.to_rfc3339() }),
    )
}

async fn read(schema: &rim_api::AppSchema, who: &Caller) -> Vec<Value> {
    exec_ok(schema, who.request(READ, json!({}))).await["projects"]["projects"]
        .as_array()
        .expect("a list")
        .clone()
}

fn time(value: &Value) -> DateTime<Utc> {
    value.as_str().expect("a time").parse().expect("RFC 3339")
}

async fn set_kind(ctx: &TestCtx, who: &Caller, kind: &str) {
    ctx.conn
        .execute_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                r#"UPDATE "user" SET kind = '{kind}' WHERE id = '{}'"#,
                who.user_id
            ),
        ))
        .await
        .expect("kind");
}

async fn rows(ctx: &TestCtx, who: &Caller) -> i64 {
    ctx.conn
        .query_one_raw(Statement::from_string(
            DbBackend::Postgres,
            format!(
                "SELECT count(*) FROM person_project WHERE user_id = '{}'",
                who.user_id
            ),
        ))
        .await
        .expect("count")
        .expect("a row")
        .try_get_by_index::<i64>(0)
        .expect("count")
}

/// Nothing is stored at first; a save is stored and read back; an older edit answers the stored
/// project with `stored: false`; an edit at the same time or later replaces it; an `editedAt` in
/// the future is stored as the server's clock.
#[tokio::test]
async fn the_newest_edit_is_kept() {
    let ctx = TestCtx::new().await;
    let schema = ctx.build_schema(RegistrationMode::InviteOnly).await;
    let ada = ctx.create_user("ada").await;
    let ada = ctx.caller(&ada).await;
    assert_eq!(read(&schema, &ada).await, Vec::<Value>::new());

    let id = new_id();
    let made = Utc::now() - Duration::minutes(10);
    let first = exec_ok(&schema, save(&ada, project(&id, "  First  "), made)).await;
    let answer = &first["saveProject"];
    assert_eq!(answer["stored"], json!(true));
    assert_eq!(answer["project"]["id"], json!(id));
    assert_eq!(answer["project"]["name"], json!("First"));
    assert_eq!(
        answer["project"]["places"],
        json!({ WORKSPACE: { "all": false, "channelIds": [CHANNEL] } })
    );
    assert_eq!(
        answer["project"]["links"],
        json!([{ "label": "Board", "url": "https://example.com/board" }])
    );
    assert_eq!(answer["project"]["deleted"], json!(false));
    let stored_at = time(&answer["project"]["editedAt"]);
    assert!(
        (stored_at - made).num_milliseconds().abs() < 1,
        "{stored_at}"
    );

    assert_eq!(read(&schema, &ada).await, vec![answer["project"].clone()]);

    let older = exec_ok(
        &schema,
        save(&ada, project(&id, "Older"), made - Duration::minutes(1)),
    )
    .await;
    assert_eq!(older["saveProject"]["stored"], json!(false));
    assert_eq!(older["saveProject"]["project"]["name"], json!("First"));

    let same = exec_ok(&schema, save(&ada, project(&id, "Same"), stored_at)).await;
    assert_eq!(same["saveProject"]["stored"], json!(true));
    assert_eq!(same["saveProject"]["project"]["name"], json!("Same"));

    let future = exec_ok(
        &schema,
        save(
            &ada,
            project(&id, "Future"),
            Utc::now() + Duration::days(30),
        ),
    )
    .await;
    assert_eq!(future["saveProject"]["stored"], json!(true));
    let clamped = time(&future["saveProject"]["project"]["editedAt"]);
    assert!(clamped <= Utc::now(), "{clamped}");

    let now = exec_ok(&schema, save(&ada, project(&id, "Now"), Utc::now())).await;
    assert_eq!(
        now["saveProject"]["stored"],
        json!(true),
        "a clamped edit doesn't win over the next real one"
    );
    assert_eq!(rows(&ctx, &ada).await, 1);
}

/// A deletion is read back as a deleted project with no name, places or links; an older save
/// keeps it deleted; a newer save revives it.
#[tokio::test]
async fn a_deletion_stays_until_a_newer_save() {
    let ctx = TestCtx::new().await;
    let schema = ctx.build_schema(RegistrationMode::InviteOnly).await;
    let ada = ctx.create_user("ada").await;
    let ada = ctx.caller(&ada).await;
    let id = new_id();
    let made = Utc::now() - Duration::minutes(10);
    exec_ok(&schema, save(&ada, project(&id, "Doomed"), made)).await;

    let deleted = exec_ok(&schema, delete(&ada, &id, made + Duration::minutes(5))).await;
    assert_eq!(deleted["deleteProject"]["stored"], json!(true));
    let gone = &deleted["deleteProject"]["project"];
    assert_eq!(gone["id"], json!(id));
    assert_eq!(gone["deleted"], json!(true));
    assert_eq!(gone["name"], Value::Null);
    assert_eq!(gone["places"], Value::Null);
    assert_eq!(gone["links"], Value::Null);
    assert_eq!(read(&schema, &ada).await, vec![gone.clone()]);

    let stale = exec_ok(
        &schema,
        save(&ada, project(&id, "Stale"), made + Duration::minutes(1)),
    )
    .await;
    assert_eq!(stale["saveProject"]["stored"], json!(false));
    assert_eq!(stale["saveProject"]["project"]["deleted"], json!(true));

    let stale_delete = exec_ok(&schema, delete(&ada, &id, made)).await;
    assert_eq!(stale_delete["deleteProject"]["stored"], json!(false));

    let revived = exec_ok(&schema, save(&ada, project(&id, "Revived"), Utc::now())).await;
    assert_eq!(revived["saveProject"]["stored"], json!(true));
    assert_eq!(revived["saveProject"]["project"]["deleted"], json!(false));
    assert_eq!(revived["saveProject"]["project"]["name"], json!("Revived"));
    assert_eq!(rows(&ctx, &ada).await, 1);
}

/// A hundred live projects are kept and a new one past them is refused, while a live project
/// can still change, any project can be deleted, a deletion frees a place, and a deleted project
/// brought back counts as live.
#[tokio::test]
async fn a_person_keeps_at_most_a_hundred_live_projects() {
    let ctx = TestCtx::new().await;
    let schema = ctx.build_schema(RegistrationMode::InviteOnly).await;
    let ada = ctx.create_user("ada").await;
    let ada = ctx.caller(&ada).await;
    let ids: Vec<String> = (0..100).map(|_| new_id()).collect();
    for (i, id) in ids.iter().enumerate() {
        exec_ok(
            &schema,
            save(&ada, project(id, &format!("P{i}")), Utc::now()),
        )
        .await;
    }
    assert_eq!(rows(&ctx, &ada).await, 100);

    let (code, message) = exec_err(
        &schema,
        save(&ada, project(&new_id(), "One more"), Utc::now()),
    )
    .await;
    assert_eq!(code, "VALIDATION");
    assert_eq!(message, "A person keeps at most 100 projects");

    let tombstone = exec_ok(&schema, delete(&ada, &new_id(), Utc::now())).await;
    assert_eq!(
        tombstone["deleteProject"]["stored"],
        json!(true),
        "deleting a project not stored is never refused under the row limit"
    );
    let changed = exec_ok(&schema, save(&ada, project(&ids[1], "Changed"), Utc::now())).await;
    assert_eq!(changed["saveProject"]["stored"], json!(true));

    exec_ok(&schema, delete(&ada, &ids[0], Utc::now())).await;
    let replacement = exec_ok(&schema, save(&ada, project(&new_id(), "New"), Utc::now())).await;
    assert_eq!(replacement["saveProject"]["stored"], json!(true));
    let (code, message) =
        exec_err(&schema, save(&ada, project(&ids[0], "Revived"), Utc::now())).await;
    assert_eq!(code, "VALIDATION");
    assert_eq!(message, "A person keeps at most 100 projects");
    assert_eq!(rows(&ctx, &ada).await, 102);
}

/// A refused project stores nothing and the message names the check.
#[tokio::test]
async fn a_refused_project_names_the_check_and_stores_nothing() {
    let ctx = TestCtx::new().await;
    let schema = ctx.build_schema(RegistrationMode::InviteOnly).await;
    let ada = ctx.create_user("ada").await;
    let ada = ctx.caller(&ada).await;
    let with = |change: &dyn Fn(&mut Value)| {
        let mut p = project(&new_id(), "P");
        change(&mut p);
        p
    };
    for (bad, message) in [
        (
            with(&|p| p["id"] = json!("not-a-uuid")),
            "A project's id must be a UUID",
        ),
        (
            with(&|p| p["name"] = json!("x".repeat(81))),
            "A project's name must be 1 to 80 characters",
        ),
        (
            with(&|p| p["name"] = json!("a\u{0}b")),
            "A project's name must not hold control characters",
        ),
        (
            with(&|p| {
                p["places"] = json!({ WORKSPACE: { "all": true, "channelIds": [], "x": 1 } })
            }),
            "A place holds only all and channelIds",
        ),
        (
            with(&|p| p["places"] = json!({ "w1": { "all": true, "channelIds": [] } })),
            "A workspace id in places must be a UUID",
        ),
        (
            with(&|p| p["links"] = json!([{ "label": "L", "url": "javascript:alert(1)" }])),
            "A link's URL must be an absolute http or https URL",
        ),
        (
            with(&|p| {
                p["links"] =
                    json!((0..21)
                    .map(|i| json!({ "label": format!("L{i}"), "url": "https://example.com" }))
                    .collect::<Vec<_>>())
            }),
            "A project holds at most 20 links",
        ),
    ] {
        let (code, got) = exec_err(&schema, save(&ada, bad, Utc::now())).await;
        assert_eq!(code, "VALIDATION");
        assert!(got.contains(message), "{got}");
    }
    let (code, got) = exec_err(&schema, delete(&ada, "nope", Utc::now())).await;
    assert_eq!(code, "VALIDATION");
    assert!(got.contains("A project's id must be a UUID"), "{got}");

    let mut unknown = project(&new_id(), "P");
    unknown["color"] = json!("red");
    let res = schema.execute(save(&ada, unknown, Utc::now())).await;
    assert!(!res.errors.is_empty(), "an unknown field is refused");
    assert_eq!(rows(&ctx, &ada).await, 0);
}

/// Each person reads and changes only their own projects, even under the same id.
#[tokio::test]
async fn nobody_reads_or_changes_another_persons_projects() {
    let ctx = TestCtx::new().await;
    let schema = ctx.build_schema(RegistrationMode::InviteOnly).await;
    let ada = ctx.create_user("ada").await;
    let bob = ctx.create_user("bob").await;
    let (ada, bob) = (ctx.caller(&ada).await, ctx.caller(&bob).await);
    let id = new_id();
    exec_ok(
        &schema,
        save(
            &ada,
            project(&id, "Ada's"),
            Utc::now() - Duration::minutes(5),
        ),
    )
    .await;

    assert_eq!(read(&schema, &bob).await, Vec::<Value>::new());
    let bobs = exec_ok(&schema, save(&bob, project(&id, "Bob's"), Utc::now())).await;
    assert_eq!(bobs["saveProject"]["stored"], json!(true));
    exec_ok(&schema, delete(&bob, &id, Utc::now())).await;

    let adas = read(&schema, &ada).await;
    assert_eq!(adas.len(), 1);
    assert_eq!(adas[0]["name"], json!("Ada's"));
    assert_eq!(adas[0]["deleted"], json!(false));
}

/// No session is `UNAUTHENTICATED`; a person from another server and a bot are `FORBIDDEN`
/// from every root.
#[tokio::test]
async fn people_from_other_servers_bots_and_strangers_are_refused() {
    let ctx = TestCtx::new().await;
    let schema = ctx.build_schema(RegistrationMode::InviteOnly).await;
    let id = new_id();
    let calls = [
        (READ, json!({})),
        (
            SAVE,
            json!({ "project": project(&id, "P"), "editedAt": Utc::now().to_rfc3339() }),
        ),
        (
            DELETE,
            json!({ "id": id, "editedAt": Utc::now().to_rfc3339() }),
        ),
    ];
    assert_each_refused(&schema, &calls, "UNAUTHENTICATED", anonymous_request).await;
    for kind in ["remote", "bot"] {
        let user = ctx.create_user(kind).await;
        let who = ctx.caller(&user).await;
        set_kind(&ctx, &who, kind).await;
        assert_each_refused_as(&schema, &who, &calls, "FORBIDDEN").await;
        assert_eq!(rows(&ctx, &who).await, 0, "{kind}");
    }
}

/// The projects stay while the deletion waits out its grace period and the purge removes them,
/// deleted ones included.
#[tokio::test]
async fn the_projects_stay_through_the_grace_period_and_go_with_the_purge() {
    let ctx = TestCtx::new().await;
    let (schema, provider) =
        ctx.build_with_deletion_grace(Duration::days(14), RegistrationMode::Open);
    let ada = ctx.enrolled("ada", 61).await;
    let bob = ctx.enrolled("bob", 62).await;
    exec_ok(
        &schema,
        save(&ada.caller, project(&new_id(), "Ada"), Utc::now()),
    )
    .await;
    exec_ok(&schema, delete(&ada.caller, &new_id(), Utc::now())).await;
    exec_ok(
        &schema,
        save(&bob.caller, project(&new_id(), "Bob"), Utc::now()),
    )
    .await;
    exec_ok(
        &schema,
        ada.caller.request(REQUEST_DELETION, json!({ "u": "ada" })),
    )
    .await;

    let waiting = purge_deleted_accounts(provider.account_deletion_service().as_ref())
        .await
        .expect("run");
    assert_eq!(waiting.purged.len(), 0);
    assert_eq!(rows(&ctx, &ada.caller).await, 2);
    assert_eq!(read(&schema, &ada.caller).await.len(), 2);

    ctx.conn
        .execute_unprepared(&format!(
            r#"UPDATE "user" SET deletion_scheduled_for = now() - interval '1 minute'
               WHERE id = '{}'"#,
            ada.caller.user_id
        ))
        .await
        .expect("grace over");
    let run = purge_deleted_accounts(provider.account_deletion_service().as_ref())
        .await
        .expect("run");
    assert_eq!(run.failed, vec![]);
    assert_eq!(run.purged.len(), 1);
    assert_eq!(rows(&ctx, &ada.caller).await, 0);
    assert_eq!(rows(&ctx, &bob.caller).await, 1);
}

/// The hourly purge removes a deletion the server stored more than 90 days ago, after which the
/// id can be saved anew; newer deletions and live projects stay.
#[tokio::test]
async fn deletions_older_than_ninety_days_are_purged() {
    let ctx = TestCtx::new().await;
    let schema = ctx.build_schema(RegistrationMode::InviteOnly).await;
    let ada = ctx.create_user("ada").await;
    let ada = ctx.caller(&ada).await;
    let (old, recent, live) = (new_id(), new_id(), new_id());
    exec_ok(&schema, delete(&ada, &old, Utc::now())).await;
    exec_ok(&schema, delete(&ada, &recent, Utc::now())).await;
    exec_ok(&schema, save(&ada, project(&live, "Live"), Utc::now())).await;
    for (id, days) in [(&old, 91), (&recent, 89), (&live, 400)] {
        ctx.conn
            .execute_unprepared(&format!(
                "UPDATE person_project SET updated_at = now() - interval '{days} days', \
                     edited_at = now() - interval '{days} days' \
                 WHERE project_id = '{id}'"
            ))
            .await
            .expect("age");
    }

    let repo = SeaOrmProjectRepository::new(ctx.conn.clone().into());
    assert_eq!(purge_deleted_projects(&repo).await, Some(1));
    let left: Vec<Value> = read(&schema, &ada)
        .await
        .into_iter()
        .map(|p| p["id"].clone())
        .collect();
    assert_eq!(left.len(), 2);
    assert!(left.contains(&json!(recent)) && left.contains(&json!(live)));

    let again = exec_ok(
        &schema,
        save(&ada, project(&old, "Old"), Utc::now() - Duration::days(100)),
    )
    .await;
    assert_eq!(
        again["saveProject"]["stored"],
        json!(true),
        "with the deletion purged any edit is kept"
    );
}
