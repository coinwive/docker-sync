#!/usr/bin/env bash
# gh-sync.sh: Trigger universal container image sync on GitHub Actions via `gh` CLI
# without opening GitHub Settings UI or exposing passwords in plaintext workflow inputs.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# Prefer the native Rust `docker-sync dispatch` subcommand when compiled or installed
if [[ -x "$PROJECT_ROOT/target/release/docker-sync" ]]; then
  exec "$PROJECT_ROOT/target/release/docker-sync" dispatch "$@"
elif command -v docker-sync >/dev/null 2>&1; then
  exec docker-sync dispatch "$@"
fi

usage() {
  cat <<'EOF'
Usage:
  ./scripts/gh-sync.sh -r <registry|preset> [-n <namespace>] [--repo <name>] [-t <tag>] \
    [-u <username>] [-p <password> | --password-stdin] [--profile <PROFILE>] \
    [--naming auto|flatten|leaf|preserve] [--platforms <list>] [-R <owner/repo>] [--watch] \
    [IMAGE_OR_MAPPING...]

Examples:
  # Sync to Docker Hub reusing source image names and tags:
  printf '%s' "$DOCKER_TOKEN" | ./scripts/gh-sync.sh \
    -r dockerhub -n myuser -u myuser --password-stdin --naming leaf \
    clickhouse:26.9 apache/kafka:4.4.0

  # Sync to Huawei Cloud SWR or Aliyun ACR using preset shorthand:
  ./scripts/gh-sync.sh -r swr:cn-east-3 -n prod-org -u "cn-east-3@AK" -p "$SWR_PASS" \
    "apache/kafka:4.4.0 => kafka"
EOF
}

REGISTRY=""
NAMESPACE=""
REPO_NAME=""
TAG=""
NAMING="auto"
PLATFORMS="auto"
PROFILE="DEFAULT"
USERNAME=""
PASSWORD=""
PASSWORD_STDIN="false"
GH_REPO=""
GIT_REF=""
WORKFLOW="sync.yml"
WATCH="false"
IMAGES=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    -h|--help) usage; exit 0 ;;
    -r|--registry) REGISTRY="$2"; shift 2 ;;
    -n|--namespace|--org) NAMESPACE="$2"; shift 2 ;;
    --repo|--repository|--name) REPO_NAME="$2"; shift 2 ;;
    -t|--tag) TAG="$2"; shift 2 ;;
    --naming) NAMING="$2"; shift 2 ;;
    --platforms) PLATFORMS="$2"; shift 2 ;;
    --profile) PROFILE="$(printf '%s' "$2" | tr '[:lower:]' '[:upper:]')"; shift 2 ;;
    -u|--username) USERNAME="$2"; shift 2 ;;
    -p|--password) PASSWORD="$2"; shift 2 ;;
    --password-stdin) PASSWORD_STDIN="true"; shift ;;
    -R|--github-repo) GH_REPO="$2"; shift 2 ;;
    --ref|--branch) GIT_REF="$2"; shift 2 ;;
    --workflow) WORKFLOW="$2"; shift 2 ;;
    --watch) WATCH="true"; shift ;;
    --) shift; IMAGES+=("$@"); break ;;
    -*) echo "Unknown flag: $1" >&2; usage >&2; exit 1 ;;
    *) IMAGES+=("$1"); shift ;;
  esac
done

if [[ -z "$REGISTRY" ]]; then
  echo "Error: --registry (-r) is required." >&2
  usage >&2
  exit 1
fi

if [[ "$PASSWORD_STDIN" == "true" ]]; then
  IFS= read -r PASSWORD || true
fi

REPO_ARGS=()
if [[ -n "$GH_REPO" ]]; then
  REPO_ARGS=(-R "$GH_REPO")
fi

if [[ -n "$USERNAME" || -n "$PASSWORD" ]]; then
  if [[ -z "$USERNAME" || -z "$PASSWORD" ]]; then
    echo "Error: both --username and --password (or --password-stdin) must be provided together." >&2
    exit 1
  fi
  if [[ "$PROFILE" == "DEFAULT" ]]; then
    USER_KEY="REGISTRY_USERNAME"
    PASS_KEY="REGISTRY_PASSWORD"
  else
    USER_KEY="${PROFILE}_USERNAME"
    PASS_KEY="${PROFILE}_PASSWORD"
  fi
  echo "Updating encrypted secrets ($USER_KEY, $PASS_KEY) via gh..."
  printf '%s' "$USERNAME" | gh secret set "$USER_KEY" "${REPO_ARGS[@]}"
  printf '%s' "$PASSWORD" | gh secret set "$PASS_KEY" "${REPO_ARGS[@]}"
fi

WF_ARGS=("workflow" "run" "$WORKFLOW" "${REPO_ARGS[@]}" -f "registry=$REGISTRY" -f "naming=$NAMING" -f "platforms=$PLATFORMS" -f "secret_profile=$PROFILE")
[[ -n "$GIT_REF" ]] && WF_ARGS+=(--ref "$GIT_REF")
[[ -n "$NAMESPACE" ]] && WF_ARGS+=(-f "namespace=$NAMESPACE")
[[ -n "$REPO_NAME" ]] && WF_ARGS+=(-f "repository=$REPO_NAME")
[[ -n "$TAG" ]] && WF_ARGS+=(-f "tag=$TAG")
if [[ ${#IMAGES[@]} -gt 0 ]]; then
  JOINED="$(printf '%s; ' "${IMAGES[@]}")"
  JOINED="${JOINED%; }"
  WF_ARGS+=(-f "images=$JOINED")
fi

echo "Dispatching $WORKFLOW on GitHub Actions..."
gh "${WF_ARGS[@]}"
echo "Dispatched successfully."

if [[ "$WATCH" == "true" ]]; then
  gh run watch "${REPO_ARGS[@]}"
fi
