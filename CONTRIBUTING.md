# Contributing

## Setup

You need a stable Rust toolchain (edition 2024, Rust 1.100+). Optional:
`cargo-sweep` (`cargo install cargo-sweep --locked`) for `make gc`.

```bash
make check   # fmt-check, clippy (-D warnings), tests: what CI runs
make test    # just the tests
make help    # every target
```

`make build` runs `gc` first, which prunes stale `target/` output and caps
Docker's build cache; it never fails the build.

## Layout

Ports and adapters: the core decides, adapters talk HTTP, the binary wires
them up.

| Path                 | What it is                                                                            |
| -------------------- | ------------------------------------------------------------------------------------- |
| `crates/core`        | `Source` and `Target` traits, `Options`, `run()` and its `Report`. No I/O.            |
| `crates/github`      | `Source` for GitHub: PAT (`/user/repos`) or GitHub App (`/installation/repositories`) |
| `crates/forgejo`     | `Target` for Forgejo: repo state, `mirror-sync`, `repos/migrate`                      |
| `apps/gh-to-forgejo` | CLI: clap flags, secrets via `mbr-config`, logs via `mbr-telemetry`                   |

To mirror from somewhere else (GitLab, say), add a crate implementing
`Source`; the core and Forgejo adapter don't change.

## Decisions

- **One repo failing never stops the run.** Each outcome lands in the
  report; the exit code is 1 if any failed.
- **Existing non-mirror repos are never touched.** The state comes from
  Forgejo's `mirror` flag, not from whether a sync call happens to fail.
- **No short-lived credential is stored with a mirror.** A GitHub App
  installation token expires in an hour; private repos need
  `MIRROR_GITHUB_TOKEN` (or a PAT `GITHUB_TOKEN`) or they're skipped.
- **Public mirrors store no credential.**
- **New mirrors get Actions turned off** unless they carry
  `.forgejo/workflows`. Forgejo fires `push` workflows on every mirror sync
  and, when there's no `.forgejo/workflows`, runs `.github/workflows`: GitHub
  CI that fails on a Forgejo runner (no `gh`, Docker or Rust; the job token
  is a Forgejo one). `--mirror-actions` opts out. Existing mirrors are left
  as they are.
- **Archived repos are skipped by default**: they don't change, and the
  shell version's habit of mirroring them made every run longer.
- Shared crates (`mbr-config`, `mbr-telemetry`) come from
  `github.com/mbround18/mbround18-shared` by tag. Missing features go
  upstream, not into this repo.

## Tests

Deterministic and offline. The core is tested with in-memory fakes; each
adapter against an `axum` server on `127.0.0.1:0` that plays GitHub or
Forgejo. `crates/github/tests/fixtures/test-only-app-key.pem` is a
throwaway key generated for those tests; it signs nothing real.

## Pull requests

Keep them focused, run `make check`, and update `README.md` or
`docs/guides/` when a flag, variable or behaviour changes.

## License

By contributing, you agree that your contributions are released into the
public domain under the [Unlicense](LICENSE).
