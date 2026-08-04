#!/usr/bin/env bash
#
# sync.sh
#
# Mirrors every repo owned by a GitHub user (public AND private) into a
# Forgejo instance as a true (pull) mirror, preserving visibility.
# Safe to re-run on a schedule (cron): existing mirrors are just triggered
# to sync instead of being recreated.
#
# Auth (one of the following two methods):
#
#   1. Personal access token
#        GITHUB_TOKEN                GitHub PAT with "repo" scope
#
#   2. GitHub App installation (used automatically when GITHUB_TOKEN is unset)
#        GITHUB_APP_ID                App ID of the GitHub App
#        GITHUB_APP_PRIVATE_KEY       PEM-encoded private key contents
#        GITHUB_APP_PRIVATE_KEY_PATH  ...or a path to the .pem file instead
#        GITHUB_APP_INSTALLATION_ID   Installation ID (optional; auto-detected
#                                      for GITHUB_OWNER if omitted)
#
# Required env vars:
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

: "${FORGEJO_TOKEN:?FORGEJO_TOKEN env var is required}"

for bin in curl jq; do
  command -v "$bin" >/dev/null 2>&1 || { echo "Missing required dependency: $bin" >&2; exit 1; }
done

GH_API="https://api.github.com"
FJ_API="${FORGEJO_URL%/}/api/v1"

log()  { printf '%s\n' "$*" >&2; }
note() { log "  -> $*"; }

# ---------- GitHub auth ----------
# Falls back to a GitHub App installation token when GITHUB_TOKEN isn't set.
b64url() { openssl base64 -A | tr '+/' '-_' | tr -d '='; }

github_app_jwt() {
  command -v openssl >/dev/null 2>&1 || { echo "Missing required dependency: openssl (needed for GITHUB_APP_* auth)" >&2; exit 1; }

  local key_file cleanup_key=false
  if [ -n "${GITHUB_APP_PRIVATE_KEY_PATH:-}" ]; then
    key_file="$GITHUB_APP_PRIVATE_KEY_PATH"
  elif [ -n "${GITHUB_APP_PRIVATE_KEY:-}" ]; then
    key_file="$(mktemp)"
    cleanup_key=true
    # Support keys stored with literal "\n" (common in env-var/secret stores).
    printf '%s' "$GITHUB_APP_PRIVATE_KEY" | sed 's/\\n/\n/g' > "$key_file"
    chmod 600 "$key_file"
  else
    echo "GITHUB_APP_PRIVATE_KEY or GITHUB_APP_PRIVATE_KEY_PATH is required for GitHub App auth" >&2
    exit 1
  fi

  local now iat exp header payload signing_input signature
  now="$(date +%s)"
  iat=$((now - 60))       # allow for clock drift
  exp=$((now + 570))      # GitHub caps JWT lifetime at 10 minutes
  header='{"alg":"RS256","typ":"JWT"}'
  payload="$(jq -n --argjson iat "$iat" --argjson exp "$exp" --arg iss "$GITHUB_APP_ID" \
    '{iat: $iat, exp: $exp, iss: $iss}')"
  signing_input="$(printf '%s' "$header" | b64url).$(printf '%s' "$payload" | b64url)"
  signature="$(printf '%s' "$signing_input" | openssl dgst -sha256 -sign "$key_file" | b64url)"

  [ "$cleanup_key" = true ] && rm -f "$key_file"

  printf '%s.%s' "$signing_input" "$signature"
}

github_app_installation_token() {
  local jwt="$1"
  local installation_id="${GITHUB_APP_INSTALLATION_ID:-}"

  if [ -z "$installation_id" ]; then
    note "GITHUB_APP_INSTALLATION_ID not set -> looking up installation for '${GITHUB_OWNER}'"
    installation_id="$(curl -sS -H "Authorization: Bearer ${jwt}" -H "Accept: application/vnd.github+json" \
      "${GH_API}/app/installations" | jq -r --arg owner "$GITHUB_OWNER" \
      '.[] | select(.account.login == $owner) | .id' | head -n1)"
    if [ -z "$installation_id" ]; then
      echo "Could not find a GitHub App installation for owner '${GITHUB_OWNER}'" >&2
      exit 1
    fi
  fi

  local resp token
  resp="$(curl -sS -X POST -H "Authorization: Bearer ${jwt}" -H "Accept: application/vnd.github+json" \
    "${GH_API}/app/installations/${installation_id}/access_tokens")"
  token="$(echo "$resp" | jq -r '.token // empty')"
  if [ -z "$token" ]; then
    echo "Failed to obtain GitHub App installation token: $(echo "$resp" | jq -r '.message // .')" >&2
    exit 1
  fi
  printf '%s' "$token"
}

if [ -z "${GITHUB_TOKEN:-}" ]; then
  if [ -n "${GITHUB_APP_ID:-}" ]; then
    log "GITHUB_TOKEN not set -> authenticating as GitHub App ${GITHUB_APP_ID}"
    GITHUB_TOKEN="$(github_app_installation_token "$(github_app_jwt)")"
  else
    echo "Either GITHUB_TOKEN or GITHUB_APP_ID (+ GITHUB_APP_PRIVATE_KEY[_PATH]) must be set" >&2
    exit 1
  fi
fi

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
