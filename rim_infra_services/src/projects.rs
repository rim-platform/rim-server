//! The signed-in person's projects: the checks a project passes and the newest-edit-wins save
//! and deletion.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rim_core::host::model::UserKind;
use rim_core::projects::model::{
    Project, ProjectId, ProjectLimits, ProjectLink, ProjectPlace, ProjectWrite,
};
use rim_core::projects::repository::ProjectRepository;
use rim_core::user::model::UserId;
use rim_services::projects::dto::{ProjectDto, ProjectSavedDto};
use rim_services::projects::request::{DeleteProjectCmd, SaveProjectCmd};
use rim_services::projects::service::ProjectService;
use rim_services::{Actor, ServiceError, ServiceResult};
use uuid::Uuid;

/// The most projects a person keeps that are not deleted.
pub(crate) const MAX_PROJECTS: u64 = 100;
/// The most projects a person keeps, deleted ones counted until they are purged.
pub(crate) const MAX_PROJECT_ROWS: u64 = 1000;
/// Both limits, as the repository checks them.
const LIMITS: ProjectLimits = ProjectLimits {
    live: MAX_PROJECTS,
    rows: MAX_PROJECT_ROWS,
};
/// The refusal of a save that would make a project live past [`MAX_PROJECTS`].
const TOO_MANY_LIVE: &str = "A person keeps at most 100 projects";
/// The refusal of a save or deletion that would add a row past [`MAX_PROJECT_ROWS`].
const TOO_MANY_ROWS: &str =
    "A person keeps at most 1000 projects, deleted ones counted for 90 days";
/// The most characters of a project's name and of a link's label, after trimming.
const MAX_TEXT_CHARS: usize = 80;
/// The most workspaces a project holds.
const MAX_PLACES: usize = 50;
/// The most channels a project holds in one workspace.
const MAX_CHANNELS: usize = 200;
/// The most links a project keeps.
const MAX_LINKS: usize = 20;
/// The most characters of a link's URL.
const MAX_URL_CHARS: usize = 2048;
/// The most bytes a project takes as compact JSON, `{ id, name, places, links }`.
const MAX_PROJECT_BYTES: usize = 64 * 1024;

/// The projects service on the account's own server.
pub(crate) struct DefaultProjectService {
    repo: Arc<dyn ProjectRepository>,
}

impl DefaultProjectService {
    pub(crate) fn new(repo: Arc<dyn ProjectRepository>) -> Self {
        Self { repo }
    }

    /// Refuse anyone but an account of this server: a person from another server keeps their
    /// projects at their own server, and a bot has none.
    async fn ensure_local(&self, user_id: UserId) -> ServiceResult<()> {
        match self.repo.account_kind(user_id).await? {
            Some(UserKind::Local) => Ok(()),
            Some(UserKind::Remote) => Err(ServiceError::Forbidden(
                "a person from another server keeps their projects at their own server".to_string(),
            )),
            Some(UserKind::Bot) => {
                Err(ServiceError::Forbidden("a bot has no projects".to_string()))
            }
            None => Err(ServiceError::NotFound),
        }
    }

    /// Store `project` (`None` deletes it) unless the stored row is newer, an `edited_at` later
    /// than the server's clock counting as the clock.
    async fn write(
        &self,
        user_id: UserId,
        project_id: ProjectId,
        project: Option<Project>,
        edited_at: DateTime<Utc>,
    ) -> ServiceResult<ProjectSavedDto> {
        let edited_at = edited_at.min(Utc::now());
        match self
            .repo
            .save_unless_newer(user_id, project_id, project, edited_at, LIMITS)
            .await?
        {
            ProjectWrite::Stored(row) => Ok(ProjectSavedDto {
                stored: true,
                project: row.into(),
            }),
            ProjectWrite::Kept(row) => Ok(ProjectSavedDto {
                stored: false,
                project: row.into(),
            }),
            ProjectWrite::TooManyLive => Err(invalid(TOO_MANY_LIVE)),
            ProjectWrite::TooManyRows => Err(invalid(TOO_MANY_ROWS)),
        }
    }
}

fn invalid(message: &str) -> ServiceError {
    ServiceError::Validation(message.to_string())
}

/// `value` trimmed, when it is 1 to [`MAX_TEXT_CHARS`] characters with no control character.
///
/// # Errors
///
/// `Validation` naming `what` and the check it fails.
fn checked_text(value: &str, what: &str) -> ServiceResult<String> {
    let trimmed = value.trim();
    if !(1..=MAX_TEXT_CHARS).contains(&trimmed.chars().count()) {
        return Err(ServiceError::Validation(format!(
            "{what} must be 1 to 80 characters"
        )));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(ServiceError::Validation(format!(
            "{what} must not hold control characters"
        )));
    }
    Ok(trimmed.to_string())
}

/// A workspace or channel id in `places`, a UUID.
fn parse_id(value: &str, message: &str) -> ServiceResult<Uuid> {
    Uuid::parse_str(value).map_err(|_| invalid(message))
}

/// Read one workspace's entry of `places`: `{ "all": bool, "channelIds": [id] }`.
///
/// # Errors
///
/// `Validation` naming the first check the entry fails.
fn parse_place(value: &serde_json::Value) -> ServiceResult<ProjectPlace> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("A place must be a JSON object"))?;
    if object.keys().any(|k| k != "all" && k != "channelIds") {
        return Err(invalid("A place holds only all and channelIds"));
    }
    let all = object
        .get("all")
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| invalid("A place's all must be true or false"))?;
    let listed = object
        .get("channelIds")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| invalid("A place's channelIds must be a list"))?;
    if listed.len() > MAX_CHANNELS {
        return Err(invalid("A place holds at most 200 channels"));
    }
    if all && !listed.is_empty() {
        return Err(invalid(
            "A place holding the whole workspace lists no channels",
        ));
    }
    let mut seen = HashSet::new();
    let mut channel_ids = Vec::with_capacity(listed.len());
    for item in listed {
        let id = item
            .as_str()
            .ok_or_else(|| invalid("A channel id must be a UUID"))
            .and_then(|s| parse_id(s, "A channel id must be a UUID"))?;
        if !seen.insert(id) {
            return Err(invalid("A channel appears twice in a place"));
        }
        channel_ids.push(id);
    }
    Ok(ProjectPlace { all, channel_ids })
}

/// Read `places`: an object of at most [`MAX_PLACES`] workspaces keyed by workspace id.
///
/// # Errors
///
/// `Validation` naming the first check the places fail.
fn parse_places(value: &serde_json::Value) -> ServiceResult<BTreeMap<Uuid, ProjectPlace>> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("A project's places must be a JSON object"))?;
    if object.len() > MAX_PLACES {
        return Err(invalid("A project holds at most 50 workspaces"));
    }
    let mut places = BTreeMap::new();
    for (key, place) in object {
        let workspace_id = parse_id(key, "A workspace id in places must be a UUID")?;
        let place = parse_place(place)?;
        if places.insert(workspace_id, place).is_some() {
            return Err(invalid("A workspace appears twice in places"));
        }
    }
    Ok(places)
}

/// Check a link: a label as [`checked_text`] and an absolute `http` or `https` URL of at most
/// [`MAX_URL_CHARS`] characters. Returns it trimmed.
///
/// # Errors
///
/// `Validation` naming the first check the link fails.
fn checked_link(link: &ProjectLink) -> ServiceResult<ProjectLink> {
    let label = checked_text(&link.label, "A link's label")?;
    let url = link.url.trim();
    if url.chars().count() > MAX_URL_CHARS {
        return Err(invalid("A link's URL must be at most 2048 characters"));
    }
    let absolute = !url.chars().any(char::is_control)
        && url::Url::parse(url).is_ok_and(|parsed| {
            matches!(parsed.scheme(), "http" | "https")
                && parsed.host_str().is_some_and(|host| !host.is_empty())
        });
    if !absolute {
        return Err(invalid(
            "A link's URL must be an absolute http or https URL",
        ));
    }
    Ok(ProjectLink {
        label,
        url: url.to_string(),
    })
}

/// Check a project as a client sent it and return it as it is stored: the name and labels
/// trimmed, the ids read as UUIDs.
///
/// # Errors
///
/// `Validation` naming the first check the project fails.
fn checked_project(cmd: &SaveProjectCmd) -> ServiceResult<Project> {
    let name = checked_text(&cmd.name, "A project's name")?;
    let places = parse_places(&cmd.places)?;
    if cmd.links.len() > MAX_LINKS {
        return Err(invalid("A project holds at most 20 links"));
    }
    let links = cmd
        .links
        .iter()
        .map(checked_link)
        .collect::<ServiceResult<Vec<_>>>()?;
    let project = Project {
        id: cmd.id,
        name,
        places,
        links,
    };
    let bytes = serde_json::to_vec(&project)
        .map_err(|e| ServiceError::Internal(Some(e.into())))?
        .len();
    if bytes > MAX_PROJECT_BYTES {
        return Err(invalid("A project must be at most 64 KiB"));
    }
    Ok(project)
}

#[async_trait]
impl ProjectService for DefaultProjectService {
    async fn projects(&self, actor: Actor) -> ServiceResult<Vec<ProjectDto>> {
        self.ensure_local(actor.user_id).await?;
        Ok(self
            .repo
            .list(actor.user_id)
            .await?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    async fn save_project(&self, cmd: SaveProjectCmd) -> ServiceResult<ProjectSavedDto> {
        let user_id = cmd.actor.user_id;
        self.ensure_local(user_id).await?;
        let project = checked_project(&cmd)?;
        self.write(user_id, cmd.id, Some(project), cmd.edited_at)
            .await
    }

    async fn delete_project(&self, cmd: DeleteProjectCmd) -> ServiceResult<ProjectSavedDto> {
        let user_id = cmd.actor.user_id;
        self.ensure_local(user_id).await?;
        self.write(user_id, cmd.id, None, cmd.edited_at).await
    }
}

#[cfg(test)]
mod tests {
    use chrono::Duration;
    use rim_core::projects::model::StoredProject;
    use rim_core::projects::repository::MockProjectRepository;
    use serde_json::json;

    use super::*;

    const WORKSPACE: &str = "0193a5b0-0000-7000-8000-000000000001";
    const CHANNEL: &str = "0193a5b0-0000-7000-8000-000000000002";

    fn cmd() -> SaveProjectCmd {
        SaveProjectCmd {
            actor: Actor::new(UserId::new()),
            id: ProjectId::new(),
            name: "Launch".to_string(),
            places: json!({ WORKSPACE: { "all": false, "channelIds": [CHANNEL] } }),
            links: vec![link("Board", "https://example.com/board")],
            edited_at: Utc::now(),
        }
    }

    fn link(label: &str, url: &str) -> ProjectLink {
        ProjectLink {
            label: label.to_string(),
            url: url.to_string(),
        }
    }

    fn uuid(i: usize) -> String {
        format!("0193a5b0-0000-7000-8000-{i:012}")
    }

    fn message(result: ServiceResult<Project>) -> String {
        match result {
            Err(ServiceError::Validation(message)) => message,
            other => panic!("expected a validation error, got {other:?}"),
        }
    }

    fn refused(change: impl FnOnce(&mut SaveProjectCmd)) -> String {
        let mut cmd = cmd();
        change(&mut cmd);
        message(checked_project(&cmd))
    }

    fn repo_of(kind: UserKind) -> MockProjectRepository {
        let mut repo = MockProjectRepository::new();
        repo.expect_account_kind()
            .returning(move |_| Box::pin(async move { Ok(Some(kind)) }));
        repo
    }

    fn stored_row(
        user_id: UserId,
        project_id: ProjectId,
        project: Option<Project>,
        edited_at: DateTime<Utc>,
    ) -> StoredProject {
        StoredProject {
            user_id,
            project_id,
            project,
            edited_at,
            updated_at: edited_at,
        }
    }

    #[test]
    fn a_project_is_stored_trimmed_with_its_ids_read() {
        let mut cmd = cmd();
        cmd.name = "  Launch  ".to_string();
        cmd.links = vec![link(" Board ", " https://example.com/board ")];
        cmd.places = json!({
            WORKSPACE.to_uppercase(): { "all": false, "channelIds": [CHANNEL] },
            uuid(9): { "all": true, "channelIds": [] },
        });
        let project = checked_project(&cmd).expect("valid");
        assert_eq!(project.name, "Launch");
        assert_eq!(
            project.links,
            vec![link("Board", "https://example.com/board")]
        );
        assert_eq!(
            project.places_json(),
            json!({
                WORKSPACE: { "all": false, "channelIds": [CHANNEL] },
                uuid(9): { "all": true, "channelIds": [] },
            })
        );
    }

    #[test]
    fn names_and_labels_are_counted_in_characters_after_trimming() {
        let eighty = "é".repeat(80);
        let mut ok = cmd();
        ok.name = format!(" {eighty} ");
        ok.links = vec![link(&eighty, "https://example.com")];
        assert!(checked_project(&ok).is_ok());
        for name in ["é".repeat(81), String::new(), "   ".to_string()] {
            assert_eq!(
                refused(|c| c.name = name.clone()),
                "A project's name must be 1 to 80 characters"
            );
        }
        assert_eq!(
            refused(|c| c.name = "a\u{7}b".to_string()),
            "A project's name must not hold control characters"
        );
        assert_eq!(
            refused(|c| c.name = "a\nb".to_string()),
            "A project's name must not hold control characters"
        );
        assert_eq!(
            refused(|c| c.links = vec![link(&"x".repeat(81), "https://example.com")]),
            "A link's label must be 1 to 80 characters"
        );
        assert_eq!(
            refused(|c| c.links = vec![link(" ", "https://example.com")]),
            "A link's label must be 1 to 80 characters"
        );
        assert_eq!(
            refused(|c| c.links = vec![link("a\tb", "https://example.com")]),
            "A link's label must not hold control characters"
        );
    }

    #[test]
    fn fifty_workspaces_pass_and_fifty_one_are_refused() {
        let fifty: serde_json::Map<String, serde_json::Value> = (0..50)
            .map(|i| (uuid(i), json!({ "all": true, "channelIds": [] })))
            .collect();
        let mut ok = cmd();
        ok.places = serde_json::Value::Object(fifty.clone());
        assert!(checked_project(&ok).is_ok());
        let mut over = fifty;
        over.insert(uuid(50), json!({ "all": true, "channelIds": [] }));
        assert_eq!(
            refused(|c| c.places = serde_json::Value::Object(over)),
            "A project holds at most 50 workspaces"
        );
    }

    #[test]
    fn two_hundred_channels_pass_and_two_hundred_and_one_are_refused() {
        let two_hundred: Vec<String> = (0..200).map(uuid).collect();
        let mut ok = cmd();
        ok.places = json!({ WORKSPACE: { "all": false, "channelIds": two_hundred.clone() } });
        assert!(checked_project(&ok).is_ok());
        let mut over = two_hundred;
        over.push(uuid(200));
        assert_eq!(
            refused(|c| c.places = json!({ WORKSPACE: { "all": false, "channelIds": over } })),
            "A place holds at most 200 channels"
        );
    }

    #[test]
    fn twenty_links_pass_and_twenty_one_are_refused() {
        let twenty: Vec<ProjectLink> = (0..20)
            .map(|i| link(&format!("l{i}"), "https://example.com"))
            .collect();
        let mut ok = cmd();
        ok.links = twenty.clone();
        assert!(checked_project(&ok).is_ok());
        let mut over = twenty;
        over.push(link("l20", "https://example.com"));
        assert_eq!(
            refused(|c| c.links = over),
            "A project holds at most 20 links"
        );
    }

    #[test]
    fn a_link_is_an_absolute_http_or_https_url_of_at_most_2048_characters() {
        for url in [
            "http://example.com",
            "https://example.com/a?b=c#d",
            "https://192.0.2.1:8443/x",
        ] {
            let mut ok = cmd();
            ok.links = vec![link("l", url)];
            assert!(checked_project(&ok).is_ok(), "{url}");
        }
        let base = "https://example.com/";
        let at_bound = format!("{base}{}", "a".repeat(MAX_URL_CHARS - base.len()));
        let mut ok = cmd();
        ok.links = vec![link("l", &at_bound)];
        assert!(checked_project(&ok).is_ok());
        assert_eq!(
            refused(|c| c.links = vec![link("l", &format!("{at_bound}a"))]),
            "A link's URL must be at most 2048 characters"
        );
        for url in [
            "",
            "example.com",
            "/relative/path",
            "ftp://example.com/file",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "mailto:someone@example.com",
            "data:text/html,hi",
            "https://",
            "https://exa\u{7}mple.com",
        ] {
            assert_eq!(
                refused(|c| c.links = vec![link("l", url)]),
                "A link's URL must be an absolute http or https URL",
                "{url}"
            );
        }
    }

    #[test]
    fn each_check_of_places_names_what_failed() {
        let cases = [
            (json!([]), "A project's places must be a JSON object"),
            (
                json!({ "not-a-uuid": { "all": true, "channelIds": [] } }),
                "A workspace id in places must be a UUID",
            ),
            (
                json!({ WORKSPACE: { "all": true, "channelIds": [] },
                        WORKSPACE.to_uppercase(): { "all": true, "channelIds": [] } }),
                "A workspace appears twice in places",
            ),
            (json!({ WORKSPACE: [] }), "A place must be a JSON object"),
            (
                json!({ WORKSPACE: { "all": true, "channelIds": [], "name": "x" } }),
                "A place holds only all and channelIds",
            ),
            (
                json!({ WORKSPACE: { "channelIds": [] } }),
                "A place's all must be true or false",
            ),
            (
                json!({ WORKSPACE: { "all": "yes", "channelIds": [] } }),
                "A place's all must be true or false",
            ),
            (
                json!({ WORKSPACE: { "all": false } }),
                "A place's channelIds must be a list",
            ),
            (
                json!({ WORKSPACE: { "all": true, "channelIds": [CHANNEL] } }),
                "A place holding the whole workspace lists no channels",
            ),
            (
                json!({ WORKSPACE: { "all": false, "channelIds": ["general"] } }),
                "A channel id must be a UUID",
            ),
            (
                json!({ WORKSPACE: { "all": false, "channelIds": [7] } }),
                "A channel id must be a UUID",
            ),
            (
                json!({ WORKSPACE: { "all": false,
                                     "channelIds": [CHANNEL, CHANNEL.to_uppercase()] } }),
                "A channel appears twice in a place",
            ),
        ];
        for (places, expected) in cases {
            let shown = places.to_string();
            assert_eq!(refused(|c| c.places = places), expected, "{shown}");
        }
    }

    #[test]
    fn a_place_may_hold_no_channels_and_a_project_no_places_or_links() {
        let mut ok = cmd();
        ok.places = json!({ WORKSPACE: { "all": false, "channelIds": [] } });
        assert!(checked_project(&ok).is_ok());
        ok.places = json!({});
        ok.links = vec![];
        assert!(checked_project(&ok).is_ok());
    }

    #[test]
    fn a_project_of_64_kib_passes_and_one_byte_more_is_refused() {
        let base_url = "https://e.co/";
        let sized = |channels: usize, path: usize| -> (SaveProjectCmd, usize) {
            let places: serde_json::Map<String, serde_json::Value> = (0..channels)
                .collect::<Vec<_>>()
                .chunks(MAX_CHANNELS)
                .enumerate()
                .map(|(w, chunk)| {
                    let ids: Vec<String> = chunk.iter().map(|&c| uuid(c)).collect();
                    (
                        uuid(100_000 + w),
                        json!({ "all": false, "channelIds": ids }),
                    )
                })
                .collect();
            let mut c = cmd();
            c.places = serde_json::Value::Object(places);
            c.links = vec![link("l", &format!("{base_url}{}", "a".repeat(path)))];
            let bytes = serde_json::to_vec(&checked_project(&c).expect("valid"))
                .expect("serialize")
                .len();
            (c, bytes)
        };
        let mut channels = 0;
        let mut bytes = sized(channels, 0).1;
        while MAX_PROJECT_BYTES - bytes >= 2000 {
            channels += 40;
            bytes = sized(channels, 0).1;
        }
        let path = MAX_PROJECT_BYTES - bytes;
        let (at_bound, exact) = sized(channels, path);
        assert_eq!(exact, MAX_PROJECT_BYTES);
        assert!(checked_project(&at_bound).is_ok());
        let mut over = at_bound;
        over.links[0].url.push('a');
        assert_eq!(
            message(checked_project(&over)),
            "A project must be at most 64 KiB"
        );
    }

    #[tokio::test]
    async fn a_save_is_stored_with_the_time_the_person_made_it() {
        let cmd = cmd();
        let edited_at = Utc::now() - Duration::minutes(5);
        let mut repo = repo_of(UserKind::Local);
        repo.expect_save_unless_newer()
            .withf(move |_, _, project, at, limits| {
                project.as_ref().is_some_and(|p| p.name == "Launch")
                    && *at == edited_at
                    && *limits
                        == ProjectLimits {
                            live: 100,
                            rows: 1000,
                        }
            })
            .returning(|user_id, project_id, project, at, _| {
                Box::pin(async move {
                    Ok(ProjectWrite::Stored(stored_row(
                        user_id, project_id, project, at,
                    )))
                })
            });
        let saved = DefaultProjectService::new(Arc::new(repo))
            .save_project(SaveProjectCmd { edited_at, ..cmd })
            .await
            .expect("save");
        assert!(saved.stored);
        assert_eq!(saved.project.edited_at, edited_at);
        assert_eq!(saved.project.name.as_deref(), Some("Launch"));
        assert!(!saved.project.deleted);
    }

    #[tokio::test]
    async fn an_edited_at_in_the_future_counts_as_the_server_clock() {
        let before = Utc::now();
        let mut repo = repo_of(UserKind::Local);
        repo.expect_save_unless_newer()
            .withf(move |_, _, _, at, _| *at >= before && *at <= Utc::now())
            .returning(|user_id, project_id, project, at, _| {
                Box::pin(async move {
                    Ok(ProjectWrite::Stored(stored_row(
                        user_id, project_id, project, at,
                    )))
                })
            });
        let saved = DefaultProjectService::new(Arc::new(repo))
            .save_project(SaveProjectCmd {
                edited_at: Utc::now() + Duration::days(365),
                ..cmd()
            })
            .await
            .expect("save");
        assert!(saved.project.edited_at <= Utc::now());
    }

    #[tokio::test]
    async fn an_older_edit_answers_the_stored_project_deleted_or_not() {
        let newer = Utc::now() - Duration::minutes(1);
        let mut repo = repo_of(UserKind::Local);
        repo.expect_save_unless_newer()
            .returning(move |user_id, project_id, _, _, _| {
                Box::pin(async move {
                    Ok(ProjectWrite::Kept(stored_row(
                        user_id, project_id, None, newer,
                    )))
                })
            });
        let saved = DefaultProjectService::new(Arc::new(repo))
            .save_project(SaveProjectCmd {
                edited_at: newer - Duration::minutes(10),
                ..cmd()
            })
            .await
            .expect("save");
        assert!(!saved.stored);
        assert!(saved.project.deleted);
        assert_eq!(saved.project.name, None);
        assert_eq!(saved.project.places, None);
        assert_eq!(saved.project.links, None);
        assert_eq!(saved.project.edited_at, newer);
    }

    #[tokio::test]
    async fn a_deletion_stores_no_project() {
        let mut repo = repo_of(UserKind::Local);
        repo.expect_save_unless_newer()
            .withf(|_, _, project, _, limits| project.is_none() && *limits == LIMITS)
            .returning(|user_id, project_id, project, at, _| {
                Box::pin(async move {
                    Ok(ProjectWrite::Stored(stored_row(
                        user_id, project_id, project, at,
                    )))
                })
            });
        let id = ProjectId::new();
        let deleted = DefaultProjectService::new(Arc::new(repo))
            .delete_project(DeleteProjectCmd {
                actor: Actor::new(UserId::new()),
                id,
                edited_at: Utc::now(),
            })
            .await
            .expect("delete");
        assert!(deleted.stored);
        assert!(deleted.project.deleted);
        assert_eq!(deleted.project.id, id);
    }

    #[tokio::test]
    async fn each_limit_is_refused_with_its_own_message() {
        for (write, expected) in [
            (
                ProjectWrite::TooManyLive,
                "A person keeps at most 100 projects",
            ),
            (
                ProjectWrite::TooManyRows,
                "A person keeps at most 1000 projects, deleted ones counted for 90 days",
            ),
        ] {
            let mut repo = repo_of(UserKind::Local);
            repo.expect_save_unless_newer()
                .returning(move |_, _, _, _, _| {
                    let write = write.clone();
                    Box::pin(async move { Ok(write) })
                });
            let service = DefaultProjectService::new(Arc::new(repo));
            let err = service.save_project(cmd()).await.expect_err("refused");
            assert!(
                matches!(&err, ServiceError::Validation(m) if m == expected),
                "{err:?}"
            );
            let err = service
                .delete_project(DeleteProjectCmd {
                    actor: Actor::new(UserId::new()),
                    id: ProjectId::new(),
                    edited_at: Utc::now(),
                })
                .await
                .expect_err("refused");
            assert!(
                matches!(&err, ServiceError::Validation(m) if m == expected),
                "{err:?}"
            );
        }
    }

    #[tokio::test]
    async fn an_invalid_project_stores_nothing() {
        let mut repo = repo_of(UserKind::Local);
        repo.expect_save_unless_newer().never();
        let err = DefaultProjectService::new(Arc::new(repo))
            .save_project(SaveProjectCmd {
                name: String::new(),
                ..cmd()
            })
            .await
            .expect_err("refused");
        assert!(matches!(err, ServiceError::Validation(_)));
    }

    #[tokio::test]
    async fn a_person_from_another_server_and_a_bot_are_refused_everything() {
        for kind in [UserKind::Remote, UserKind::Bot] {
            let mut repo = repo_of(kind);
            repo.expect_list().never();
            repo.expect_save_unless_newer().never();
            let service = DefaultProjectService::new(Arc::new(repo));
            let actor = Actor::new(UserId::new());
            assert!(matches!(
                service.projects(actor).await,
                Err(ServiceError::Forbidden(_))
            ));
            assert!(matches!(
                service
                    .save_project(SaveProjectCmd { actor, ..cmd() })
                    .await,
                Err(ServiceError::Forbidden(_))
            ));
            assert!(matches!(
                service
                    .delete_project(DeleteProjectCmd {
                        actor,
                        id: ProjectId::new(),
                        edited_at: Utc::now(),
                    })
                    .await,
                Err(ServiceError::Forbidden(_))
            ));
        }
    }

    #[tokio::test]
    async fn the_owner_reads_their_projects_deleted_ones_included() {
        let user_id = UserId::new();
        let at = Utc::now();
        let kept = checked_project(&cmd()).expect("valid");
        let mut repo = repo_of(UserKind::Local);
        repo.expect_list()
            .withf(move |id| *id == user_id)
            .returning(move |user_id| {
                let kept = kept.clone();
                Box::pin(async move {
                    Ok(vec![
                        stored_row(user_id, kept.id, Some(kept.clone()), at),
                        stored_row(user_id, ProjectId::new(), None, at),
                    ])
                })
            });
        let projects = DefaultProjectService::new(Arc::new(repo))
            .projects(Actor::new(user_id))
            .await
            .expect("read");
        assert_eq!(projects.len(), 2);
        assert_eq!(projects[0].name.as_deref(), Some("Launch"));
        assert_eq!(
            projects[0].places,
            Some(json!({ WORKSPACE: { "all": false, "channelIds": [CHANNEL] } }))
        );
        assert!(projects[1].deleted);
    }

    #[test]
    fn debug_output_leaves_the_project_out() {
        let mut cmd = cmd();
        cmd.name = "secret-name".to_string();
        cmd.links = vec![link("secret-label", "https://secret.example")];
        let project = checked_project(&cmd).expect("valid");
        let row = stored_row(UserId::new(), project.id, Some(project.clone()), Utc::now());
        let dto = ProjectDto::from(row.clone());
        for printed in [
            format!("{cmd:?}"),
            format!("{project:?}"),
            format!("{row:?}"),
            format!("{dto:?}"),
        ] {
            for secret in ["secret", WORKSPACE, CHANNEL] {
                assert!(!printed.contains(secret), "{printed}");
            }
        }
    }
}
