#!/usr/bin/env bash
# The stored Servo engine for this checkout (release.yml; .github/workflows/servo-engine-build.yml).
#
#   tools/find-servo-engine.sh windows|linux|macos
#
# Looks for the unexpired artifact "$SERVO_ENGINE_ARTIFACT-<os>-<tree hash of engines/servo>"
# uploaded by a push or manual run of servo-engine-build.yml on main in this repository, and
# writes its run id and name to $GITHUB_OUTPUT (run-id=, name=). Any other artifact is ignored,
# whatever its name says: one from a pull request, a fork, another branch or another workflow
# (review F1). Writes nothing when there is none: the release then builds the engine itself.
# Needs GH_TOKEN with actions: read, GITHUB_REPOSITORY and GITHUB_OUTPUT.
set -euo pipefail

os="${1:?usage: find-servo-engine.sh windows|linux|macos}"
case "$os" in windows|linux|macos) ;; *) echo "unknown system $os" >&2; exit 2 ;; esac
prefix="${SERVO_ENGINE_ARTIFACT:?}"
repo="${GITHUB_REPOSITORY:?}"
workflow="${SERVO_ENGINE_WORKFLOW:-.github/workflows/servo-engine-build.yml}"

tree=$(git rev-parse HEAD:engines/servo)
name="$prefix-$os-$tree"
repo_id=$(gh api "repos/$repo" --jq .id)

# newest first; a run is trusted by what GitHub says of it, not by the artifact's name
runs=$(gh api "repos/$repo/actions/artifacts?name=$name&per_page=100" --jq \
  "[.artifacts[] | select(.expired == false and .workflow_run.repository_id == $repo_id
     and .workflow_run.head_repository_id == $repo_id and .workflow_run.head_branch == \"main\")]
   | sort_by(.created_at) | reverse | .[].workflow_run.id")

for run in $runs; do
  info=$(gh api "repos/$repo/actions/runs/$run" --jq '"\(.path) \(.event) \(.head_branch) \(.head_repository.full_name)"')
  read -r path event branch from <<< "$info"
  if [ "$path" = "$workflow" ] && { [ "$event" = push ] || [ "$event" = workflow_dispatch ]; } \
     && [ "$branch" = main ] && [ "$from" = "$repo" ]; then
    echo "Stored Servo engine $name from run $run ($event on main)."
    { echo "run-id=$run"; echo "name=$name"; } >> "${GITHUB_OUTPUT:?}"
    exit 0
  fi
  echo "Ignored $name from run $run: $info"
done
echo "No stored Servo engine $name: this release builds it."
