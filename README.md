# gh-to-forgejo

Mirror every GitHub repo you own, public and private, into a
[Forgejo](https://forgejo.org) instance as a pull mirror. Safe to run again
and again: existing mirrors are synced, missing ones are created, anything
else is left alone.

## Quick start

```bash
make release
export GITHUB_TOKEN=github_pat_xxx   # fine-grained, read-only Contents + Metadata
export FORGEJO_TOKEN=xxx             # write:repository, read:user
./target/release/gh-to-forgejo --dry-run   # see what would happen
./target/release/gh-to-forgejo
```

Each run, for every repo the GitHub user owns:

- **missing on Forgejo:** created as a pull mirror, keeping visibility,
  description, wiki, issues, labels, milestones, PRs, releases and LFS;
- **new mirrors get Actions turned off** unless the repo has
  `.forgejo/workflows`, so Forgejo doesn't rerun GitHub CI on every sync;
- **already a mirror:** synced now (Forgejo also re-pulls every
  `MIRROR_INTERVAL`);
- **exists but isn't a mirror:** left alone;
- **fork, archived or excluded:** skipped unless you ask for it.

It exits 0 when every repo was handled, 1 if any failed, 2 on a
configuration error.

## Configuration

| Variable              | Flag                 | Default                  | Meaning                                                                                    |
| --------------------- | -------------------- | ------------------------ | ------------------------------------------------------------------------------------------ |
| `FORGEJO_TOKEN`       |                      | required                 | Forgejo API token                                                                          |
| `GITHUB_TOKEN`        |                      | required\*               | GitHub PAT that lists your repos                                                           |
| `MIRROR_GITHUB_TOKEN` |                      | `GITHUB_TOKEN`           | Long-lived read-only PAT stored with private mirrors                                       |
| `GITHUB_OWNER`        | `--github-owner`     | `mbround18`              | Whose repos to mirror                                                                      |
| `FORGEJO_URL`         | `--forgejo-url`      | `https://git.boop.ninja` | Forgejo base URL                                                                           |
| `FORGEJO_OWNER`       | `--forgejo-owner`    | `mbround18`              | User or org that owns the mirrors                                                          |
| `MIRROR_INTERVAL`     | `--mirror-interval`  | `8h`                     | How often Forgejo re-pulls new mirrors                                                     |
| `INCLUDE_FORKS`       | `--include-forks`    | off                      | Mirror forks too                                                                           |
| `INCLUDE_ARCHIVED`    | `--include-archived` | off                      | Mirror archived repos too                                                                  |
| `EXCLUDE`             | `--exclude`          | none                     | Comma-separated repo names to skip                                                         |
| `MIRROR_ACTIONS`      | `--mirror-actions`   | off                      | Keep Actions on for new mirrors (otherwise only repos with `.forgejo/workflows` keep them) |
| `GH_TO_FORGEJO_LOG`   |                      | `info`                   | Log filter (`RUST_LOG` syntax)                                                             |

Every token also works as `NAME_FILE` (a path) or `NAME_BASE64`.

\* Or authenticate as a GitHub App: see
[docs/guides/github-app.md](docs/guides/github-app.md).

## Guides

- [Run it nightly on Forgejo Actions](docs/guides/forgejo-actions.md)
- [Authenticate as a GitHub App](docs/guides/github-app.md)

## Security

The credential stored with a private mirror is what Forgejo uses for every
later fetch, so use a fine-grained PAT that can only read the repos'
contents, and only point this at a Forgejo instance you trust. Public repos
are mirrored without storing any credential.

## License

Public domain, [Unlicense](LICENSE).
