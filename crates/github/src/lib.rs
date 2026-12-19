//! GitHub as the mirror [`Source`].
//!
//! With a token (classic or fine-grained PAT) it lists `/user/repos` owned by
//! the user. As a GitHub App it signs a JWT, exchanges it for an installation
//! token and lists `/installation/repositories`: installation tokens are not
//! a user, so `/user/repos` would refuse them.

use std::time::{SystemTime, UNIX_EPOCH};

use gh_to_forgejo_core::{Error, Source, SourceRepo};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::{Client, RequestBuilder};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};

pub const DEFAULT_API: &str = "https://api.github.com";
const PER_PAGE: usize = 100;

pub enum Auth {
    Token(SecretString),
    App {
        app_id: String,
        /// PEM; literal `\n` sequences (common in secret stores) are accepted.
        private_key: SecretString,
        /// Looked up from the owner's installation when unset.
        installation_id: Option<u64>,
    },
}

pub struct GitHub {
    http: Client,
    api: String,
    owner: String,
    auth: Auth,
}

impl GitHub {
    pub fn new(api: &str, owner: impl Into<String>, auth: Auth) -> Self {
        Self {
            http: Client::builder()
                .user_agent(concat!("gh-to-forgejo/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("reqwest client with static config"),
            api: api.trim_end_matches('/').to_owned(),
            owner: owner.into(),
            auth,
        }
    }

    fn get(&self, path: &str, bearer: &str) -> RequestBuilder {
        self.http
            .get(format!("{}{path}", self.api))
            .header("Accept", "application/vnd.github+json")
            .header("Authorization", format!("Bearer {bearer}"))
    }

    async fn installation_token(
        &self,
        app_id: &str,
        private_key: &SecretString,
        installation_id: Option<u64>,
    ) -> Result<SecretString, Error> {
        let jwt = app_jwt(app_id, private_key, unix_now())?;
        let id = match installation_id {
            Some(id) => id,
            None => {
                let installations: Vec<Installation> = json(
                    self.get("/app/installations?per_page=100", &jwt),
                    "list installations",
                )
                .await?;
                installations
                    .into_iter()
                    .find(|i| i.account.login.eq_ignore_ascii_case(&self.owner))
                    .map(|i| i.id)
                    .ok_or_else(|| {
                        Error(format!("no GitHub App installation for '{}'", self.owner))
                    })?
            }
        };
        let request = self
            .http
            .post(format!("{}/app/installations/{id}/access_tokens", self.api))
            .header("Accept", "application/vnd.github+json")
            .header("Authorization", format!("Bearer {jwt}"));
        let token: AccessToken = json(request, "create installation token").await?;
        Ok(SecretString::from(token.token))
    }
}

#[derive(Serialize)]
struct Claims<'a> {
    iat: u64,
    exp: u64,
    iss: &'a str,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// RS256 app JWT, backdated a minute for clock drift; GitHub caps the
/// lifetime at ten minutes.
fn app_jwt(app_id: &str, private_key: &SecretString, now: u64) -> Result<String, Error> {
    let pem = private_key.expose_secret().replace("\\n", "\n");
    let key = EncodingKey::from_rsa_pem(pem.as_bytes())
        .map_err(|e| Error(format!("GitHub App private key: {e}")))?;
    let claims = Claims {
        iat: now - 60,
        exp: now + 540,
        iss: app_id,
    };
    jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &key)
        .map_err(|e| Error(format!("signing GitHub App JWT: {e}")))
}

#[derive(Deserialize)]
struct Installation {
    id: u64,
    account: Account,
}

#[derive(Deserialize)]
struct Account {
    login: String,
}

#[derive(Deserialize)]
struct AccessToken {
    token: String,
}

#[derive(Deserialize)]
struct ApiRepo {
    name: String,
    private: bool,
    fork: bool,
    #[serde(default)]
    archived: bool,
    clone_url: String,
    description: Option<String>,
    owner: Account,
}

#[derive(Deserialize)]
struct InstallationRepos {
    repositories: Vec<ApiRepo>,
}

impl From<ApiRepo> for SourceRepo {
    fn from(r: ApiRepo) -> Self {
        SourceRepo {
            name: r.name,
            private: r.private,
            fork: r.fork,
            archived: r.archived,
            clone_url: r.clone_url,
            description: r.description.filter(|d| !d.is_empty()),
        }
    }
}

#[derive(Deserialize)]
struct ApiMessage {
    message: Option<String>,
}

async fn json<T: for<'de> Deserialize<'de>>(
    request: RequestBuilder,
    what: &str,
) -> Result<T, Error> {
    let response = request
        .send()
        .await
        .map_err(|e| Error(format!("{what}: {e}")))?;
    let status = response.status();
    if !status.is_success() {
        let message = response
            .json::<ApiMessage>()
            .await
            .ok()
            .and_then(|m| m.message)
            .unwrap_or_default();
        return Err(Error(
            format!("{what}: HTTP {status} {message}")
                .trim_end()
                .to_owned(),
        ));
    }
    response
        .json()
        .await
        .map_err(|e| Error(format!("{what}: {e}")))
}

impl Source for GitHub {
    async fn list_repos(&self) -> Result<Vec<SourceRepo>, Error> {
        let mut repos = Vec::new();
        match &self.auth {
            Auth::Token(token) => {
                for page in 1.. {
                    let path =
                        format!("/user/repos?affiliation=owner&per_page={PER_PAGE}&page={page}");
                    let batch: Vec<ApiRepo> =
                        json(self.get(&path, token.expose_secret()), "list repos").await?;
                    let done = batch.len() < PER_PAGE;
                    repos.extend(batch);
                    if done {
                        break;
                    }
                }
            }
            Auth::App {
                app_id,
                private_key,
                installation_id,
            } => {
                let token = self
                    .installation_token(app_id, private_key, *installation_id)
                    .await?;
                for page in 1.. {
                    let path =
                        format!("/installation/repositories?per_page={PER_PAGE}&page={page}");
                    let batch: InstallationRepos = json(
                        self.get(&path, token.expose_secret()),
                        "list installation repos",
                    )
                    .await?;
                    let done = batch.repositories.len() < PER_PAGE;
                    repos.extend(batch.repositories);
                    if done {
                        break;
                    }
                }
            }
        }
        Ok(repos
            .into_iter()
            .filter(|r| r.owner.login.eq_ignore_ascii_case(&self.owner))
            .map(SourceRepo::from)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::{Path, Query, State};
    use axum::http::{HeaderMap, StatusCode as S};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use jsonwebtoken::{DecodingKey, Validation};
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    const KEY: &str = include_str!("../tests/fixtures/test-only-app-key.pem");
    const PUB: &str = include_str!("../tests/fixtures/test-only-app-key.pub.pem");

    #[derive(Default)]
    struct Seen {
        bearers: Vec<String>,
        token_for_installation: Vec<u64>,
    }
    type Shared = Arc<Mutex<Seen>>;

    fn api_repo(name: &str, owner: &str) -> Value {
        json!({
            "name": name, "private": name.starts_with("priv"), "fork": false,
            "archived": false, "clone_url": format!("https://github.com/{owner}/{name}.git"),
            "description": "", "owner": {"login": owner}
        })
    }

    /// 150 repos: a full first page and a half-full second one.
    fn page(n: usize) -> Vec<Value> {
        let start = (n - 1) * 100;
        (start..(start + 100).min(150))
            .map(|i| api_repo(&format!("r{i:03}"), "me"))
            .collect()
    }

    fn bearer(headers: &HeaderMap) -> String {
        headers["authorization"]
            .to_str()
            .unwrap()
            .trim_start_matches("Bearer ")
            .to_owned()
    }

    async fn user_repos(
        State(seen): State<Shared>,
        headers: HeaderMap,
        Query(q): Query<HashMap<String, String>>,
    ) -> Json<Value> {
        seen.lock().unwrap().bearers.push(bearer(&headers));
        assert_eq!(q["affiliation"], "owner");
        Json(Value::Array(page(q["page"].parse().unwrap())))
    }

    async fn installations(headers: HeaderMap) -> (S, Json<Value>) {
        let jwt = bearer(&headers);
        let mut validation = Validation::new(Algorithm::RS256);
        validation.required_spec_claims = ["exp", "iat", "iss"].map(String::from).into();
        let key = DecodingKey::from_rsa_pem(PUB.as_bytes()).unwrap();
        match jsonwebtoken::decode::<Value>(&jwt, &key, &validation) {
            Ok(data) if data.claims["iss"] == "42" => (
                S::OK,
                Json(json!([
                    {"id": 1, "account": {"login": "someone-else"}},
                    {"id": 7, "account": {"login": "Me"}}
                ])),
            ),
            _ => (S::UNAUTHORIZED, Json(json!({"message": "bad jwt"}))),
        }
    }

    async fn access_token(State(seen): State<Shared>, Path(id): Path<u64>) -> (S, Json<Value>) {
        seen.lock().unwrap().token_for_installation.push(id);
        (S::CREATED, Json(json!({"token": "ghs_install"})))
    }

    async fn installation_repos(State(seen): State<Shared>, headers: HeaderMap) -> Json<Value> {
        seen.lock().unwrap().bearers.push(bearer(&headers));
        Json(json!({
            "total_count": 2,
            "repositories": [api_repo("priv-app", "me"), api_repo("org-thing", "some-org")]
        }))
    }

    async fn server() -> (String, Shared) {
        let seen = Shared::default();
        let app = Router::new()
            .route("/user/repos", get(user_repos))
            .route("/app/installations", get(installations))
            .route("/app/installations/{id}/access_tokens", post(access_token))
            .route("/installation/repositories", get(installation_repos))
            .with_state(seen.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{addr}"), seen)
    }

    #[tokio::test]
    async fn token_auth_pages_through_user_repos() {
        let (api, seen) = server().await;
        let gh = GitHub::new(&api, "me", Auth::Token(SecretString::from("ghp_x")));
        let repos = gh.list_repos().await.unwrap();
        assert_eq!(repos.len(), 150);
        assert_eq!(repos[149].name, "r149");
        assert_eq!(repos[0].description, None, "empty description is dropped");
        assert_eq!(seen.lock().unwrap().bearers, ["ghp_x", "ghp_x"]);
    }

    #[tokio::test]
    async fn app_auth_finds_the_owners_installation_and_lists_its_repos() {
        let (api, seen) = server().await;
        // Stored with literal "\n", as many secret stores do.
        let escaped = KEY.replace('\n', "\\n");
        let gh = GitHub::new(
            &api,
            "me",
            Auth::App {
                app_id: "42".into(),
                private_key: SecretString::from(escaped),
                installation_id: None,
            },
        );
        let repos = gh.list_repos().await.unwrap();
        let names: Vec<_> = repos.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["priv-app"], "other owners' repos are filtered out");
        assert!(repos[0].private);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.token_for_installation, [7]);
        assert_eq!(seen.bearers, ["ghs_install"]);
    }

    #[tokio::test]
    async fn app_auth_with_wrong_app_id_fails_cleanly() {
        let (api, _) = server().await;
        let gh = GitHub::new(
            &api,
            "me",
            Auth::App {
                app_id: "13".into(),
                private_key: SecretString::from(KEY),
                installation_id: None,
            },
        );
        let err = gh.list_repos().await.unwrap_err();
        assert_eq!(err.0, "list installations: HTTP 401 Unauthorized bad jwt");
    }

    #[test]
    fn jwt_is_backdated_and_short_lived() {
        let jwt = app_jwt("42", &SecretString::from(KEY), 1_000_000).unwrap();
        let mut validation = Validation::new(Algorithm::RS256);
        validation.validate_exp = false;
        let key = DecodingKey::from_rsa_pem(PUB.as_bytes()).unwrap();
        let claims = jsonwebtoken::decode::<Value>(&jwt, &key, &validation)
            .unwrap()
            .claims;
        assert_eq!(
            claims,
            json!({"iat": 999_940, "exp": 1_000_540, "iss": "42"})
        );
    }

    #[test]
    fn bad_key_is_reported() {
        let err = app_jwt("42", &SecretString::from("not a key"), 0).unwrap_err();
        assert!(err.0.starts_with("GitHub App private key"));
    }
}
