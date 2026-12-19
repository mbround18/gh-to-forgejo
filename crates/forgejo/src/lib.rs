//! Forgejo as the mirror [`Target`]: `GET /repos/{owner}/{name}` for state,
//! `POST .../mirror-sync` to sync, `POST /repos/migrate` to create.

use gh_to_forgejo_core::{Error, MirrorRequest, Target, TargetState};
use reqwest::{Client, RequestBuilder, StatusCode};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

pub struct Forgejo {
    http: Client,
    api: String,
    owner: String,
    token: SecretString,
    /// Stored by Forgejo with each private mirror and used for every later
    /// fetch, so it must outlive this run (a PAT, never a 1-hour App token).
    clone_token: Option<SecretString>,
    mirror_interval: String,
    /// Leave Actions on for new mirrors. Off by default: a mirror's
    /// `.github/workflows` are GitHub CI and fail on a Forgejo runner.
    mirror_actions: bool,
}

impl Forgejo {
    pub fn new(
        base_url: &str,
        owner: impl Into<String>,
        token: SecretString,
        clone_token: Option<SecretString>,
        mirror_interval: impl Into<String>,
    ) -> Self {
        Self {
            http: Client::builder()
                .user_agent(concat!("gh-to-forgejo/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("reqwest client with static config"),
            api: format!("{}/api/v1", base_url.trim_end_matches('/')),
            owner: owner.into(),
            token,
            clone_token,
            mirror_interval: mirror_interval.into(),
            mirror_actions: false,
        }
    }

    /// Keep Actions enabled on every new mirror, not only on repos that
    /// carry `.forgejo/workflows`.
    pub fn with_mirror_actions(mut self, enabled: bool) -> Self {
        self.mirror_actions = enabled;
        self
    }

    /// New mirrors keep Actions only when they bring Forgejo workflows;
    /// otherwise Forgejo would run their GitHub CI on every sync.
    async fn settle_actions(&self, name: &str) -> Result<(), Error> {
        if self.mirror_actions {
            return Ok(());
        }
        let response = self
            .authed(self.http.get(format!(
                "{}/contents/.forgejo/workflows",
                self.repo_url(name)
            )))
            .send()
            .await
            .map_err(|e| transport("check .forgejo/workflows", e))?;
        match response.status() {
            s if s.is_success() => Ok(()),
            StatusCode::NOT_FOUND => {
                let response = self
                    .authed(self.http.patch(self.repo_url(name)))
                    .json(&serde_json::json!({ "has_actions": false }))
                    .send()
                    .await
                    .map_err(|e| transport("disable Actions", e))?;
                if response.status().is_success() {
                    Ok(())
                } else {
                    Err(failure("disable Actions", response).await)
                }
            }
            _ => Err(failure("check .forgejo/workflows", response).await),
        }
    }

    /// Whether private repos can be mirrored with a lasting credential.
    pub fn can_mirror_private(&self) -> bool {
        self.clone_token.is_some()
    }

    fn authed(&self, request: RequestBuilder) -> RequestBuilder {
        request.header(
            "Authorization",
            format!("token {}", self.token.expose_secret()),
        )
    }

    fn repo_url(&self, name: &str) -> String {
        format!("{}/repos/{}/{}", self.api, self.owner, name)
    }
}

#[derive(Deserialize)]
struct RepoInfo {
    #[serde(default)]
    mirror: bool,
}

#[derive(Serialize)]
struct Migrate<'a> {
    clone_addr: &'a str,
    service: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    auth_token: Option<&'a str>,
    mirror: bool,
    mirror_interval: &'a str,
    repo_name: &'a str,
    repo_owner: &'a str,
    description: &'a str,
    private: bool,
    wiki: bool,
    issues: bool,
    labels: bool,
    milestones: bool,
    pull_requests: bool,
    releases: bool,
    lfs: bool,
}

#[derive(Deserialize)]
struct ApiMessage {
    message: Option<String>,
}

async fn failure(what: &str, response: reqwest::Response) -> Error {
    let status = response.status();
    let message = response
        .json::<ApiMessage>()
        .await
        .ok()
        .and_then(|m| m.message)
        .unwrap_or_default();
    Error(
        format!("{what}: HTTP {status} {message}")
            .trim_end()
            .to_owned(),
    )
}

fn transport(what: &str, e: reqwest::Error) -> Error {
    Error(format!("{what}: {e}"))
}

impl Target for Forgejo {
    async fn state(&self, name: &str) -> Result<TargetState, Error> {
        let response = self
            .authed(self.http.get(self.repo_url(name)))
            .send()
            .await
            .map_err(|e| transport("GET repo", e))?;
        match response.status() {
            StatusCode::NOT_FOUND => Ok(TargetState::Missing),
            s if s.is_success() => {
                let info: RepoInfo = response
                    .json()
                    .await
                    .map_err(|e| transport("GET repo", e))?;
                Ok(if info.mirror {
                    TargetState::Mirror
                } else {
                    TargetState::NotMirror
                })
            }
            _ => Err(failure("GET repo", response).await),
        }
    }

    async fn sync(&self, name: &str) -> Result<(), Error> {
        let response = self
            .authed(
                self.http
                    .post(format!("{}/mirror-sync", self.repo_url(name))),
            )
            .send()
            .await
            .map_err(|e| transport("mirror-sync", e))?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(failure("mirror-sync", response).await)
        }
    }

    async fn create(&self, request: &MirrorRequest) -> Result<(), Error> {
        // Public repos clone anonymously, so the credential is only stored
        // where it's needed.
        let auth_token = if request.private {
            match &self.clone_token {
                Some(t) => Some(t.expose_secret()),
                None => return Err(Error("private repo needs a clone token".into())),
            }
        } else {
            None
        };
        let body = Migrate {
            clone_addr: &request.clone_url,
            service: "github",
            auth_token,
            mirror: true,
            mirror_interval: &self.mirror_interval,
            repo_name: &request.name,
            repo_owner: &self.owner,
            description: request.description.as_deref().unwrap_or(""),
            private: request.private,
            wiki: true,
            issues: true,
            labels: true,
            milestones: true,
            pull_requests: true,
            releases: true,
            lfs: true,
        };
        let response = self
            .authed(self.http.post(format!("{}/repos/migrate", self.api)))
            .json(&body)
            .send()
            .await
            .map_err(|e| transport("migrate", e))?;
        if !response.status().is_success() {
            return Err(failure("migrate", response).await);
        }
        self.settle_actions(&request.name)
            .await
            .map_err(|e| Error(format!("created, but {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, StatusCode as S};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Seen {
        migrations: Vec<Value>,
        synced: Vec<String>,
        auth: Vec<String>,
        patched: Vec<(String, Value)>,
    }

    type Shared = Arc<Mutex<Seen>>;

    async fn repo(
        State(seen): State<Shared>,
        headers: HeaderMap,
        Path((_, name)): Path<(String, String)>,
    ) -> (S, Json<Value>) {
        let auth = headers["authorization"].to_str().unwrap().to_owned();
        seen.lock().unwrap().auth.push(auth);
        match name.as_str() {
            "mirrored" => (S::OK, Json(json!({"mirror": true}))),
            "pushed" => (S::OK, Json(json!({"mirror": false}))),
            "broken" => (
                S::INTERNAL_SERVER_ERROR,
                Json(json!({"message": "db down"})),
            ),
            _ => (S::NOT_FOUND, Json(json!({"message": "not found"}))),
        }
    }

    async fn patch_repo(
        State(seen): State<Shared>,
        Path((_, name)): Path<(String, String)>,
        Json(body): Json<Value>,
    ) -> (S, Json<Value>) {
        seen.lock().unwrap().patched.push((name, body));
        (S::OK, Json(json!({})))
    }

    async fn workflows(Path((_, name)): Path<(String, String)>) -> (S, Json<Value>) {
        if name == "own-ci" {
            (S::OK, Json(json!([{"name": "sync.yml"}])))
        } else {
            (S::NOT_FOUND, Json(json!({"message": "not found"})))
        }
    }

    async fn sync(State(seen): State<Shared>, Path((_, name)): Path<(String, String)>) -> S {
        seen.lock().unwrap().synced.push(name);
        S::OK
    }

    async fn migrate(State(seen): State<Shared>, Json(body): Json<Value>) -> (S, Json<Value>) {
        if body["repo_name"] == "taken" {
            return (
                S::CONFLICT,
                Json(json!({"message": "repository already exists"})),
            );
        }
        seen.lock().unwrap().migrations.push(body);
        (S::CREATED, Json(json!({})))
    }

    async fn server() -> (String, Shared) {
        let seen = Shared::default();
        let app = Router::new()
            .route("/api/v1/repos/migrate", post(migrate))
            .route("/api/v1/repos/{owner}/{name}", get(repo).patch(patch_repo))
            .route(
                "/api/v1/repos/{owner}/{name}/contents/.forgejo/workflows",
                get(workflows),
            )
            .route("/api/v1/repos/{owner}/{name}/mirror-sync", post(sync))
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}/"), seen)
    }

    fn client(base: &str, clone_token: Option<&str>) -> Forgejo {
        Forgejo::new(
            base,
            "me",
            SecretString::from("fj-token"),
            clone_token.map(SecretString::from),
            "8h",
        )
    }

    fn request(name: &str, private: bool) -> MirrorRequest {
        MirrorRequest {
            name: name.into(),
            clone_url: format!("https://github.com/me/{name}.git"),
            description: Some("desc".into()),
            private,
        }
    }

    #[tokio::test]
    async fn reads_state_from_the_mirror_flag() {
        let (base, seen) = server().await;
        let fj = client(&base, None);
        assert_eq!(fj.state("mirrored").await.unwrap(), TargetState::Mirror);
        assert_eq!(fj.state("pushed").await.unwrap(), TargetState::NotMirror);
        assert_eq!(fj.state("nope").await.unwrap(), TargetState::Missing);
        let err = fj.state("broken").await.unwrap_err();
        assert_eq!(err.0, "GET repo: HTTP 500 Internal Server Error db down");
        assert!(
            seen.lock()
                .unwrap()
                .auth
                .iter()
                .all(|a| a == "token fj-token")
        );
    }

    #[tokio::test]
    async fn sync_posts_to_mirror_sync() {
        let (base, seen) = server().await;
        client(&base, None).sync("mirrored").await.unwrap();
        assert_eq!(seen.lock().unwrap().synced, ["mirrored"]);
    }

    #[tokio::test]
    async fn public_mirror_is_created_without_a_stored_credential() {
        let (base, seen) = server().await;
        client(&base, Some("pat"))
            .create(&request("tool", false))
            .await
            .unwrap();
        let body = seen.lock().unwrap().migrations[0].clone();
        assert_eq!(body["clone_addr"], "https://github.com/me/tool.git");
        assert_eq!(body["mirror"], true);
        assert_eq!(body["mirror_interval"], "8h");
        assert_eq!(body["repo_owner"], "me");
        assert_eq!(body["description"], "desc");
        assert!(body.get("auth_token").is_none());
    }

    #[tokio::test]
    async fn private_mirror_stores_the_clone_token() {
        let (base, seen) = server().await;
        client(&base, Some("pat"))
            .create(&request("secret", true))
            .await
            .unwrap();
        let body = seen.lock().unwrap().migrations[0].clone();
        assert_eq!(body["auth_token"], "pat");
        assert_eq!(body["private"], true);

        let err = client(&base, None)
            .create(&request("secret", true))
            .await
            .unwrap_err();
        assert!(err.0.contains("clone token"));
    }

    #[tokio::test]
    async fn create_failure_carries_forgejos_message() {
        let (base, _) = server().await;
        let err = client(&base, None)
            .create(&request("taken", false))
            .await
            .unwrap_err();
        assert_eq!(
            err.0,
            "migrate: HTTP 409 Conflict repository already exists"
        );
    }

    #[tokio::test]
    async fn new_mirror_without_forgejo_workflows_gets_actions_off() {
        let (base, seen) = server().await;
        client(&base, None)
            .create(&request("tool", false))
            .await
            .unwrap();
        assert_eq!(
            seen.lock().unwrap().patched,
            [("tool".to_owned(), json!({"has_actions": false}))]
        );
    }

    #[tokio::test]
    async fn new_mirror_with_forgejo_workflows_keeps_actions() {
        let (base, seen) = server().await;
        client(&base, None)
            .create(&request("own-ci", false))
            .await
            .unwrap();
        assert!(seen.lock().unwrap().patched.is_empty());
    }

    #[tokio::test]
    async fn mirror_actions_flag_leaves_every_new_mirror_alone() {
        let (base, seen) = server().await;
        client(&base, None)
            .with_mirror_actions(true)
            .create(&request("tool", false))
            .await
            .unwrap();
        assert!(seen.lock().unwrap().patched.is_empty());
    }
}
