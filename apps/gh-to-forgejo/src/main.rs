//! Mirror every GitHub repo you own into Forgejo as a pull mirror.
//!
//! Exit codes: 0 all repos handled, 1 at least one repo failed or GitHub
//! couldn't be listed, 2 configuration error.

use std::process::ExitCode;

use clap::Parser;
use gh_to_forgejo_core::{Options, Outcome, Report, run};
use gh_to_forgejo_forgejo::Forgejo;
use gh_to_forgejo_github::{Auth, DEFAULT_API, GitHub};
use mbr_config::env::{secret, secret_opt};
use secrecy::SecretString;
use tracing::{error, info, warn};

/// Secrets are read from the environment, never flags: `NAME`, `NAME_FILE`
/// (path to a file holding it) or `NAME_BASE64`.
///
///   FORGEJO_TOKEN            Forgejo token (write:repository, read:user)
///   GITHUB_TOKEN             PAT used to list your repos, or ...
///   GITHUB_APP_ID + GITHUB_APP_PRIVATE_KEY [+ GITHUB_APP_INSTALLATION_ID]
///   MIRROR_GITHUB_TOKEN      long-lived read-only PAT stored with private
///                            mirrors; defaults to GITHUB_TOKEN. Without
///                            either, private repos are skipped.
#[derive(Parser, Debug)]
#[command(version, about, verbatim_doc_comment)]
struct Cli {
    /// GitHub user whose repos are mirrored.
    #[arg(long, env = "GITHUB_OWNER", default_value = "mbround18")]
    github_owner: String,
    /// GitHub API base URL.
    #[arg(long, env = "GITHUB_API_URL", default_value = DEFAULT_API)]
    github_api_url: String,
    /// Forgejo base URL.
    #[arg(long, env = "FORGEJO_URL", default_value = "https://git.boop.ninja")]
    forgejo_url: String,
    /// Forgejo user or org that owns the mirrors.
    #[arg(long, env = "FORGEJO_OWNER", default_value = "mbround18")]
    forgejo_owner: String,
    /// How often Forgejo re-fetches each new mirror.
    #[arg(long, env = "MIRROR_INTERVAL", default_value = "8h")]
    mirror_interval: String,
    /// Mirror forks too.
    #[arg(long, env = "INCLUDE_FORKS")]
    include_forks: bool,
    /// Mirror archived repos too.
    #[arg(long, env = "INCLUDE_ARCHIVED")]
    include_archived: bool,
    /// Repo names to leave out (comma-separated).
    #[arg(long, env = "EXCLUDE", value_delimiter = ',')]
    exclude: Vec<String>,
    /// Keep Actions on for new mirrors. By default they're turned off unless
    /// the repo has `.forgejo/workflows` (its `.github/workflows` are GitHub CI).
    #[arg(long, env = "MIRROR_ACTIONS")]
    mirror_actions: bool,
    /// Report what would happen without changing Forgejo.
    #[arg(long)]
    dry_run: bool,
}

fn github_auth() -> anyhow::Result<Auth> {
    if let Some(token) = secret_opt("GITHUB_TOKEN")? {
        return Ok(Auth::Token(token));
    }
    let Ok(app_id) = std::env::var("GITHUB_APP_ID") else {
        anyhow::bail!("set GITHUB_TOKEN, or GITHUB_APP_ID with GITHUB_APP_PRIVATE_KEY");
    };
    // GITHUB_APP_PRIVATE_KEY_PATH is the shell script's name for _FILE.
    let private_key = match std::env::var("GITHUB_APP_PRIVATE_KEY_PATH") {
        Ok(path) => SecretString::from(std::fs::read_to_string(&path)?),
        Err(_) => secret("GITHUB_APP_PRIVATE_KEY")?,
    };
    let installation_id = match std::env::var("GITHUB_APP_INSTALLATION_ID") {
        Ok(id) => Some(id.parse()?),
        Err(_) => None,
    };
    Ok(Auth::App {
        app_id,
        private_key,
        installation_id,
    })
}

fn clients(cli: &Cli) -> anyhow::Result<(GitHub, Forgejo)> {
    let forgejo_token = secret("FORGEJO_TOKEN")?;
    let auth = github_auth()?;
    let clone_token = match secret_opt("MIRROR_GITHUB_TOKEN")? {
        Some(t) => Some(t),
        // A PAT lasts; an App installation token expires in an hour.
        None => match &auth {
            Auth::Token(t) => Some(t.clone()),
            Auth::App { .. } => None,
        },
    };
    Ok((
        GitHub::new(&cli.github_api_url, &cli.github_owner, auth),
        Forgejo::new(
            &cli.forgejo_url,
            &cli.forgejo_owner,
            forgejo_token,
            clone_token,
            &cli.mirror_interval,
        )
        .with_mirror_actions(cli.mirror_actions),
    ))
}

fn summarise(report: &Report) {
    for (name, outcome) in &report.entries {
        match outcome {
            Outcome::Failed(reason) => error!(repo = %name, "{reason}"),
            Outcome::SkippedPrivateNoCredential => {
                warn!(repo = %name, "private, skipped: set MIRROR_GITHUB_TOKEN to mirror it")
            }
            other => info!(repo = %name, outcome = ?other),
        }
    }
    let n = |o: Outcome| report.count(&o);
    info!(
        created = n(Outcome::Created),
        synced = n(Outcome::Synced),
        would_create = n(Outcome::WouldCreate),
        would_sync = n(Outcome::WouldSync),
        skipped_private = n(Outcome::SkippedPrivateNoCredential),
        not_mirrors = n(Outcome::SkippedNotMirror),
        failed = report.failures(),
        total = report.entries.len(),
        "done"
    );
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let mut telemetry = mbr_telemetry::TelemetryConfig::from_env("GH_TO_FORGEJO");
    if std::env::var_os("OTEL_SERVICE_NAME").is_none() {
        telemetry.service_name = env!("CARGO_PKG_NAME").into();
    }
    let _telemetry = mbr_telemetry::init(
        telemetry
            .into_builder()
            .service_version(env!("CARGO_PKG_VERSION"))
            .finish(),
    );

    let (github, forgejo) = match clients(&cli) {
        Ok(pair) => pair,
        Err(e) => {
            error!("configuration: {e:#}");
            return ExitCode::from(2);
        }
    };
    let options = Options {
        include_forks: cli.include_forks,
        include_archived: cli.include_archived,
        exclude: cli.exclude.clone(),
        can_mirror_private: forgejo.can_mirror_private(),
        dry_run: cli.dry_run,
    };
    info!(owner = %cli.github_owner, forgejo = %cli.forgejo_url, dry_run = cli.dry_run, "mirroring");
    match run(&github, &forgejo, &options).await {
        Ok(report) => {
            summarise(&report);
            if report.failures() == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            error!("listing GitHub repos: {e}");
            ExitCode::FAILURE
        }
    }
}
