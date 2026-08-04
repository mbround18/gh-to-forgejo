# Contributing

Thanks for taking a look. This is a small, single-file shell script, so the
bar for contributing is low and the process is simple.

## Getting started

1. Fork the repo and clone your fork.
2. Make sure `bash`, `curl`, `jq`, and `shellcheck` are available locally.
3. Make your change to `sync.sh`.
4. Run `shellcheck sync.sh` and fix anything it flags.
5. Test with `--dry-run` against real (or throwaway) GitHub/Forgejo tokens
   to confirm the script does what you expect before it makes any changes.
6. Open a pull request.

## Guidelines

- Keep it a single portable shell script — no build step, no extra runtime
  dependencies beyond `curl` and `jq`.
- Prefer `set -euo pipefail`-safe patterns; don't let one failed repo abort
  the whole run unless that's genuinely the right behavior.
- Preserve idempotency: re-running the script must never duplicate or
  corrupt existing mirrors.
- Match the existing logging style (`log` / `note`) so output stays
  readable.
- Update `README.md` if you add or change an environment variable, flag, or
  behavior.

## Reporting issues

Open a GitHub issue with:

- What you ran (command + relevant env vars, redacting tokens)
- What you expected to happen
- What actually happened, including any error output

## Code of conduct

Be respectful, be constructive, assume good faith. That's it.

## License

By contributing, you agree that your contributions are released into the
public domain under the [Unlicense](LICENSE), same as the rest of the
project.
