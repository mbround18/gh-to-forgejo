# Run it nightly on Forgejo Actions

`.forgejo/workflows/sync.yml` builds the binary and runs a sync every night
at 03:17 UTC, and on demand from the Actions tab.

1. Make sure this repo exists on your Forgejo as a normal repo (not a
   mirror) with Actions enabled, and that a runner with the `docker` label
   is registered.
2. Create a Forgejo token for the mirror owner with `write:repository` and
   `read:user`.
3. Create a GitHub fine-grained PAT: resource owner = you, **All
   repositories**, permissions **Contents: Read** and **Metadata: Read**.
   Give it the longest expiry you're comfortable with and note the date; when
   it expires, private mirrors stop updating.
4. In the Forgejo repo, Settings → Actions → Secrets, add:
   - `FJ_MIRROR_TOKEN`: the Forgejo token
   - `GH_MIRROR_PAT`: the GitHub PAT

   (Secret names can't start with `GITHUB_` or `FORGEJO_`.)

5. Actions → _Sync GitHub mirrors_ → **Run workflow** to do the first sync
   now. The log ends with a `done` line counting created, synced, skipped
   and failed repos.

The job fails (red) if any single repo failed; the others are still
handled.
