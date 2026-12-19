//! Which GitHub repos become Forgejo pull mirrors, and what happens to each.
//!
//! The core knows nothing about HTTP. A [`Source`] lists the repos to mirror,
//! a [`Target`] reports what already exists and creates or syncs mirrors, and
//! [`run`] walks the list, deciding per repo. One repo failing never stops
//! the rest; it is recorded in the [`Report`].

use std::fmt;
use std::future::Future;

/// A repository on the source side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRepo {
    pub name: String,
    pub private: bool,
    pub fork: bool,
    pub archived: bool,
    pub clone_url: String,
    pub description: Option<String>,
}

/// What the target already has under a repo's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetState {
    Missing,
    Mirror,
    /// A repo exists but is not a mirror (pushed to directly). Left alone.
    NotMirror,
}

/// Everything the target needs to create one pull mirror.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorRequest {
    pub name: String,
    pub clone_url: String,
    pub description: Option<String>,
    pub private: bool,
}

/// An adapter failure, as text; adapters keep their own typed errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

pub trait Source {
    fn list_repos(&self) -> impl Future<Output = Result<Vec<SourceRepo>, Error>> + Send;
}

pub trait Target {
    fn state(&self, name: &str) -> impl Future<Output = Result<TargetState, Error>> + Send;
    fn sync(&self, name: &str) -> impl Future<Output = Result<(), Error>> + Send;
    fn create(&self, request: &MirrorRequest) -> impl Future<Output = Result<(), Error>> + Send;
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub include_forks: bool,
    pub include_archived: bool,
    /// Repo names never mirrored (exact, case-insensitive).
    pub exclude: Vec<String>,
    /// Whether the target can authenticate a clone of a private repo with a
    /// credential that outlives this run. Without one, private repos are
    /// skipped rather than created as mirrors that break later.
    pub can_mirror_private: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Created,
    Synced,
    WouldCreate,
    WouldSync,
    SkippedFork,
    SkippedArchived,
    SkippedExcluded,
    SkippedNotMirror,
    SkippedPrivateNoCredential,
    Failed(String),
}

impl Outcome {
    pub fn is_failure(&self) -> bool {
        matches!(self, Outcome::Failed(_))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub entries: Vec<(String, Outcome)>,
}

impl Report {
    pub fn failures(&self) -> usize {
        self.entries.iter().filter(|(_, o)| o.is_failure()).count()
    }

    pub fn count(&self, wanted: &Outcome) -> usize {
        self.entries.iter().filter(|(_, o)| o == wanted).count()
    }
}

/// Why a repo is skipped before the target is asked anything, if it is.
fn pre_filter(repo: &SourceRepo, options: &Options) -> Option<Outcome> {
    if options
        .exclude
        .iter()
        .any(|e| e.eq_ignore_ascii_case(&repo.name))
    {
        Some(Outcome::SkippedExcluded)
    } else if repo.fork && !options.include_forks {
        Some(Outcome::SkippedFork)
    } else if repo.archived && !options.include_archived {
        Some(Outcome::SkippedArchived)
    } else {
        None
    }
}

async fn handle<T: Target>(target: &T, repo: &SourceRepo, options: &Options) -> Outcome {
    let state = match target.state(&repo.name).await {
        Ok(state) => state,
        Err(e) => return Outcome::Failed(format!("checking Forgejo: {e}")),
    };
    match state {
        TargetState::NotMirror => Outcome::SkippedNotMirror,
        TargetState::Mirror if options.dry_run => Outcome::WouldSync,
        TargetState::Mirror => match target.sync(&repo.name).await {
            Ok(()) => Outcome::Synced,
            Err(e) => Outcome::Failed(format!("triggering sync: {e}")),
        },
        TargetState::Missing if repo.private && !options.can_mirror_private => {
            Outcome::SkippedPrivateNoCredential
        }
        TargetState::Missing if options.dry_run => Outcome::WouldCreate,
        TargetState::Missing => {
            let request = MirrorRequest {
                name: repo.name.clone(),
                clone_url: repo.clone_url.clone(),
                description: repo.description.clone(),
                private: repo.private,
            };
            match target.create(&request).await {
                Ok(()) => Outcome::Created,
                Err(e) => Outcome::Failed(format!("creating mirror: {e}")),
            }
        }
    }
}

/// Mirror every listed repo. Fails only if the source can't be listed.
pub async fn run<S: Source, T: Target>(
    source: &S,
    target: &T,
    options: &Options,
) -> Result<Report, Error> {
    let mut repos = source.list_repos().await?;
    repos.sort_by_key(|r| r.name.to_lowercase());
    let mut report = Report::default();
    for repo in &repos {
        let outcome = match pre_filter(repo, options) {
            Some(skip) => skip,
            None => handle(target, repo, options).await,
        };
        report.entries.push((repo.name.clone(), outcome));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    fn repo(name: &str) -> SourceRepo {
        SourceRepo {
            name: name.into(),
            private: false,
            fork: false,
            archived: false,
            clone_url: format!("https://github.com/me/{name}.git"),
            description: None,
        }
    }

    struct FakeSource(Result<Vec<SourceRepo>, Error>);

    impl Source for FakeSource {
        async fn list_repos(&self) -> Result<Vec<SourceRepo>, Error> {
            self.0.clone()
        }
    }

    #[derive(Default)]
    struct FakeTarget {
        states: HashMap<String, Result<TargetState, Error>>,
        fail_create: Option<String>,
        created: Mutex<Vec<MirrorRequest>>,
        synced: Mutex<Vec<String>>,
    }

    impl FakeTarget {
        fn with(mut self, name: &str, state: TargetState) -> Self {
            self.states.insert(name.into(), Ok(state));
            self
        }
    }

    impl Target for FakeTarget {
        async fn state(&self, name: &str) -> Result<TargetState, Error> {
            self.states
                .get(name)
                .cloned()
                .unwrap_or(Ok(TargetState::Missing))
        }
        async fn sync(&self, name: &str) -> Result<(), Error> {
            self.synced.lock().unwrap().push(name.into());
            Ok(())
        }
        async fn create(&self, request: &MirrorRequest) -> Result<(), Error> {
            if self.fail_create.as_deref() == Some(request.name.as_str()) {
                return Err(Error("HTTP 409".into()));
            }
            self.created.lock().unwrap().push(request.clone());
            Ok(())
        }
    }

    fn outcomes(report: &Report) -> Vec<(&str, &Outcome)> {
        report
            .entries
            .iter()
            .map(|(n, o)| (n.as_str(), o))
            .collect()
    }

    #[tokio::test]
    async fn creates_missing_and_syncs_existing_mirrors() {
        let source = FakeSource(Ok(vec![repo("old"), repo("new")]));
        let target = FakeTarget::default().with("old", TargetState::Mirror);
        let report = run(&source, &target, &Options::default()).await.unwrap();
        assert_eq!(
            outcomes(&report),
            [("new", &Outcome::Created), ("old", &Outcome::Synced)]
        );
        assert_eq!(
            target.created.lock().unwrap()[0].clone_url,
            repo("new").clone_url
        );
        assert_eq!(*target.synced.lock().unwrap(), ["old"]);
    }

    #[tokio::test]
    async fn leaves_non_mirror_repos_alone() {
        let source = FakeSource(Ok(vec![repo("pushed")]));
        let target = FakeTarget::default().with("pushed", TargetState::NotMirror);
        let report = run(&source, &target, &Options::default()).await.unwrap();
        assert_eq!(outcomes(&report), [("pushed", &Outcome::SkippedNotMirror)]);
        assert!(target.synced.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn skips_forks_archived_and_excluded_unless_asked() {
        let mut fork = repo("fork");
        fork.fork = true;
        let mut old = repo("old");
        old.archived = true;
        let source = FakeSource(Ok(vec![fork, old, repo("Secret-Sauce")]));
        let options = Options {
            exclude: vec!["secret-sauce".into()],
            ..Options::default()
        };
        let report = run(&source, &FakeTarget::default(), &options)
            .await
            .unwrap();
        assert_eq!(
            outcomes(&report),
            [
                ("fork", &Outcome::SkippedFork),
                ("old", &Outcome::SkippedArchived),
                ("Secret-Sauce", &Outcome::SkippedExcluded),
            ]
        );

        let options = Options {
            include_forks: true,
            include_archived: true,
            ..Options::default()
        };
        let report = run(&source, &FakeTarget::default(), &options)
            .await
            .unwrap();
        assert_eq!(report.count(&Outcome::Created), 3);
    }

    #[tokio::test]
    async fn private_repo_without_lasting_credential_is_skipped_not_created() {
        let mut secret = repo("secret");
        secret.private = true;
        let source = FakeSource(Ok(vec![secret]));
        let target = FakeTarget::default();
        let report = run(&source, &target, &Options::default()).await.unwrap();
        assert_eq!(
            outcomes(&report),
            [("secret", &Outcome::SkippedPrivateNoCredential)]
        );
        assert!(target.created.lock().unwrap().is_empty());

        let options = Options {
            can_mirror_private: true,
            ..Options::default()
        };
        let report = run(&source, &target, &options).await.unwrap();
        assert_eq!(outcomes(&report), [("secret", &Outcome::Created)]);
        assert!(target.created.lock().unwrap()[0].private);
    }

    #[tokio::test]
    async fn dry_run_changes_nothing() {
        let source = FakeSource(Ok(vec![repo("new"), repo("old")]));
        let target = FakeTarget::default().with("old", TargetState::Mirror);
        let options = Options {
            dry_run: true,
            ..Options::default()
        };
        let report = run(&source, &target, &options).await.unwrap();
        assert_eq!(
            outcomes(&report),
            [("new", &Outcome::WouldCreate), ("old", &Outcome::WouldSync)]
        );
        assert!(target.created.lock().unwrap().is_empty());
        assert!(target.synced.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn one_failure_does_not_stop_the_rest() {
        let source = FakeSource(Ok(vec![repo("a"), repo("b"), repo("c")]));
        let mut target = FakeTarget {
            fail_create: Some("a".into()),
            ..FakeTarget::default()
        };
        target
            .states
            .insert("b".into(), Err(Error("HTTP 500".into())));
        let report = run(&source, &target, &Options::default()).await.unwrap();
        assert_eq!(report.failures(), 2);
        assert_eq!(report.entries[2], ("c".into(), Outcome::Created));
        assert!(matches!(&report.entries[0].1, Outcome::Failed(m) if m.contains("409")));
    }

    #[tokio::test]
    async fn listing_failure_is_an_error() {
        let source = FakeSource(Err(Error("HTTP 401".into())));
        let err = run(&source, &FakeTarget::default(), &Options::default())
            .await
            .unwrap_err();
        assert_eq!(err.0, "HTTP 401");
    }
}
