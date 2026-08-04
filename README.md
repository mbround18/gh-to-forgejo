# gh-to-forgejo

Mirror every GitHub repo you own — public and private — into a
[Forgejo](https://forgejo.org) instance as a true pull mirror. One script,
no dependencies beyond `curl` and `jq`, safe to run over and over (cron
included).

## What it does

`sync.sh` talks to the GitHub and Forgejo APIs and, for every repo owned by
a given GitHub user:

- **Creates** a Forgejo pull mirror if one doesn't exist yet, preserving the
  repo's visibility (public/private), description, wiki, issues, labels,
  milestones, pull requests, releases, and LFS objects.
- **Triggers a sync** if the mirror already exists, so re-running the script
  on a schedule keeps everything up to date instead of erroring out or
  duplicating repos.
- Skips forks by default (configurable).
- Supports `--dry-run` so you can see exactly what would happen before it
  touches anything.

## Requirements

- `bash`
- `curl`
- `jq`
- `openssl` (only needed if authenticating as a GitHub App instead of a PAT)
- A GitHub credential — either a
  [personal access token](https://github.com/settings/tokens) with `repo`
  scope, or a [GitHub App](https://github.com/settings/apps) installation
  (see [GitHub App authentication](#github-app-authentication) below)
- A Forgejo API token with read/write access to repos

## Usage

```bash
export GITHUB_TOKEN=ghp_xxx
export FORGEJO_TOKEN=xxx

./sync.sh
```

Preview what would happen without making any changes:

```bash
./sync.sh --dry-run
```

### Configuration

All configuration is via environment variables.

| Variable          | Required | Default                     | Description                                     |
| ----------------- | :------: | ---------------------------- | ------------------------------------------------ |
| `GITHUB_TOKEN`    |   ✅\*   | —                             | GitHub PAT with `repo` scope                     |
| `FORGEJO_TOKEN`   |    ✅    | —                             | Forgejo API token with repo read/write scope     |
| `GITHUB_OWNER`    |          | `mbround18`                  | GitHub user/org whose repos will be mirrored     |
| `FORGEJO_URL`     |          | `https://git.boop.ninja`     | Base URL of the Forgejo instance                 |
| `FORGEJO_OWNER`   |          | `mbround18`                  | Forgejo user/org to create the mirrors under     |
| `MIRROR_INTERVAL` |          | `8h`                         | How often Forgejo itself re-pulls from GitHub    |
| `INCLUDE_FORKS`   |          | `false`                      | Set `true` to also mirror forked repos           |

\* Not required if you authenticate with a GitHub App instead — see below.

### GitHub App authentication

Prefer a GitHub App over a long-lived PAT? Set `GITHUB_APP_ID` plus a
private key and the script mints a short-lived installation token for you
on every run — no `GITHUB_TOKEN` needed. If `GITHUB_TOKEN` **is** set, it
always takes priority and App auth is skipped entirely.

| Variable                     | Required | Description                                                                       |
| ----------------------------- | :------: | ----------------------------------------------------------------------------------- |
| `GITHUB_APP_ID`               |    ✅    | App ID of your GitHub App                                                           |
| `GITHUB_APP_PRIVATE_KEY`      |  ✅\*\*  | PEM-encoded private key contents (literal `\n` line breaks are supported)           |
| `GITHUB_APP_PRIVATE_KEY_PATH` |  ✅\*\*  | ...or a path to the `.pem` file, as an alternative to inlining the key              |
| `GITHUB_APP_INSTALLATION_ID`  |          | Installation ID to authenticate as. Auto-detected from `GITHUB_OWNER` if omitted    |

\*\* Exactly one of `GITHUB_APP_PRIVATE_KEY` or `GITHUB_APP_PRIVATE_KEY_PATH`
is required.

Setup:

1. Create a GitHub App (or reuse one) with repository permissions covering
   whatever you mirror — at minimum **Contents: Read** and **Metadata:
   Read**; add **Issues**, **Pull requests**, **Wikis**, etc. read
   permissions too if you want those mirrored.
2. Install the App on `GITHUB_OWNER`'s account (or org), granting it access
   to the repos you want mirrored.
3. Generate a private key for the App and download the `.pem` file.
4. Set the env vars and run:

   ```bash
   export GITHUB_APP_ID=123456
   export GITHUB_APP_PRIVATE_KEY_PATH=/path/to/app-private-key.pem
   export FORGEJO_TOKEN=xxx

   ./sync.sh
   ```

   The script signs a JWT with the private key, exchanges it for an
   installation access token (valid ~1 hour), and uses that token for the
   rest of the run — exactly as `GITHUB_TOKEN` would be used otherwise.

   If you'd rather not keep a `.pem` file on disk (e.g. injecting the key
   from a secret manager), use `GITHUB_APP_PRIVATE_KEY` instead and pass
   the key contents directly — literal `\n` sequences are unescaped
   automatically, so single-line secret values work fine.

### Running on a schedule

The script is idempotent, so a simple cron entry is enough to keep mirrors
in sync in addition to Forgejo's own `MIRROR_INTERVAL` pulls:

```cron
0 * * * * GITHUB_TOKEN=ghp_xxx FORGEJO_TOKEN=xxx /path/to/sync.sh >> /var/log/gh-to-forgejo.log 2>&1
```

## How it works

1. Resolve a GitHub token: use `GITHUB_TOKEN` directly if set, otherwise
   sign a JWT with `GITHUB_APP_PRIVATE_KEY[_PATH]`, exchange it for an
   installation access token via the GitHub App APIs, and use that instead.
2. Paginate through `GET /user/repos?affiliation=owner` on the GitHub API to
   collect every owned repo (public and private).
3. Optionally filter out forks.
4. For each repo, check `GET /repos/{owner}/{name}` on the Forgejo API:
   - **200** → it already exists, so `POST .../mirror-sync` to trigger an
     immediate pull.
   - **anything else** → it doesn't exist yet, so `POST /repos/migrate` to
     create it as a new mirror, using the GitHub token as the mirror's auth
     credential.

## Security notes

Your GitHub token — whether a PAT or a GitHub App installation token — is
sent to Forgejo as the mirror's stored credential so it can keep pulling
from private repos. Only run this against a Forgejo instance you trust, and
scope the credential as narrowly as your GitHub account allows. GitHub App
private keys should be treated as long-lived secrets even though the tokens
they mint are short-lived; never commit a `.pem` file or inline key to the
repo.

## License

Public domain, [Unlicense](LICENSE). Do whatever you want with it.
