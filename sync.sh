#!/usr/bin/env bash
#
# sync.sh
#
# Mirrors every repo owned by a GitHub user (public AND private) into a
# Forgejo instance as a true (pull) mirror, preserving visibility.
# Safe to re-run on a schedule (cron): existing mirrors are just triggered
# to sync instead of being recreated.
#
# Required env vars:
#   GITHUB_TOKEN     GitHub PAT with "repo" scope (needed to see/clone private repos)
#   FORGEJO_TOKEN    Forgejo API token with repo:read+write scope
#
# Optional env vars (defaults shown):
#   GITHUB_OWNER=mbround18
#   FORGEJO_URL=https://git.boop.ninja
#   FORGEJO_OWNER=mbround18
#   MIRROR_INTERVAL=8h            # how often Forgejo itself re-pulls
#   INCLUDE_FORKS=false           # set true to also mirror forked repos
#
# Flags:
#   --dry-run   Print what would happen, make no changes
#
set -euo pipefail

# ---------- config ----------
GITHUB_OWNER="${GITHUB_OWNER:-mbround18}"
FORGEJO_URL="${FORGEJO_URL:-https://git.boop.ninja}"
FORGEJO_OWNER="${FORGEJO_OWNER:-mbround18}"
MIRROR_INTERVAL="${MIRROR_INTERVAL:-8h}"
INCLUDE_FORKS="${INCLUDE_FORKS:-false}"
DRY_RUN=false

for arg in "$@"; do
  case "$arg" in
    --dry-run) DRY_RUN=true ;;
    *) echo "Unknown argument: $arg" >&2; exit 1 ;;
  esac
done

: "${GITHUB_TOKEN:?GITHUB_TOKEN env var is required}"
: "${FORGEJO_TOKEN:?FORGEJO_TOKEN env var is required}"

for bin in curl jq; do
  command -v "$bin" >/dev/null 2>&1 || { echo "Missing required dependency: $bin" >&2; exit 1; }
done

GH_API="https://api.github.com"
FJ_API="${FORGEJO_URL%/}/api/v1"

log()  { printf '%s\n' "$*" >&2; }
note() { log "  -> $*"; }

gh_curl() {
  curl -sS -H "Authorization: token ${GITHUB_TOKEN}" \
          -H "Accept: application/vnd.github+json" "$@"
}

fj_curl() {
  curl -sS -H "Authorization: token ${FORGEJO_TOKEN}" \
          -H "Content-Type: application/json" "$@"
}

# ---------- fetch repo list from GitHub (paginated, includes private) ----------
log "Fetching repos for GitHub user '${GITHUB_OWNER}' (including private)..."
repos_json="[]"
page=1
while :; do
  batch="$(gh_curl "${GH_API}/user/repos?affiliation=owner&per_page=100&page=${page}")"
  count="$(echo "$batch" | jq 'length')"
  [ "$count" -eq 0 ] && break
  repos_json="$(jq -s '.[0] + .[1]' <(echo "$repos_json") <(echo "$batch"))"
  page=$((page + 1))
done

if [ "$INCLUDE_FORKS" != "true" ]; then
  repos_json="$(echo "$repos_json" | jq '[.[] | select(.fork == false)]')"
fi

total="$(echo "$repos_json" | jq 'length')"
log "Found ${total} repo(s) to mirror."

echo "$repos_json" | jq -c '.[]' | while read -r repo; do
  name="$(echo "$repo" | jq -r '.name')"
  private="$(echo "$repo" | jq -r '.private')"
  clone_url="$(echo "$repo" | jq -r '.clone_url')"
  description="$(echo "$repo" | jq -r '.description // ""')"

  log "== ${GITHUB_OWNER}/${name} (private=${private}) =="

  exists_code="$(fj_curl -o /dev/null -w '%{http_code}' "${FJ_API}/repos/${FORGEJO_OWNER}/${name}")"

  if [ "$exists_code" = "200" ]; then
    note "already exists on Forgejo -> triggering mirror sync"
    if [ "$DRY_RUN" = true ]; then
      note "[dry-run] would POST ${FJ_API}/repos/${FORGEJO_OWNER}/${name}/mirror-sync"
    else
      sync_code="$(fj_curl -o /dev/null -w '%{http_code}' -X POST \
        "${FJ_API}/repos/${FORGEJO_OWNER}/${name}/mirror-sync")"
      if [ "$sync_code" = "200" ]; then
        note "sync triggered"
      else
        note "sync request returned HTTP ${sync_code} (may not be a mirror repo, skipping)"
      fi
    fi
    continue
  fi

  note "not found on Forgejo -> creating as new mirror"
  payload="$(jq -n \
    --arg clone_addr "$clone_url" \
    --arg auth_token "$GITHUB_TOKEN" \
    --arg repo_name "$name" \
    --arg repo_owner "$FORGEJO_OWNER" \
    --arg description "$description" \
    --arg mirror_interval "$MIRROR_INTERVAL" \
    --argjson private "$private" \
    '{
      clone_addr: $clone_addr,
      service: "github",
      auth_token: $auth_token,
      mirror: true,
      mirror_interval: $mirror_interval,
      repo_name: $repo_name,
      repo_owner: $repo_owner,
      description: $description,
      private: $private,
      wiki: true,
      issues: true,
      labels: true,
      milestones: true,
      pull_requests: true,
      releases: true,
      lfs: true
    }')"

  if [ "$DRY_RUN" = true ]; then
    note "[dry-run] would POST ${FJ_API}/repos/migrate for ${name} (private=${private})"
  else
    resp="$(fj_curl -w '\n%{http_code}' -X POST "${FJ_API}/repos/migrate" -d "$payload")"
    http_code="$(echo "$resp" | tail -n1)"
    body="$(echo "$resp" | sed '$d')"
    if [ "$http_code" = "201" ]; then
      note "created"
    else
      note "FAILED (HTTP ${http_code}): $(echo "$body" | jq -r '.message // .' 2>/dev/null || echo "$body")"
    fi
  fi
done

log "Done."
