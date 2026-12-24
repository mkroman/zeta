#!/usr/bin/env bash
# Refresh vendor/rink-core from a rink revision using git subtree.
#
# Usage: hack/vendor-rink.sh <revision> [repository]
#
# <revision> is the full 40-character commit SHA at
# https://codeberg.org/tiffany/rink. [repository] optionally supplies a local
# path or alternate URL containing that revision (defaults to Codeberg),
# which is useful when Codeberg is unavailable.
set -euo pipefail

usage() {
  echo "usage: $0 <revision> [repository]" >&2
  exit 2
}

if [[ $# -lt 1 || $# -gt 2 ]]; then
  usage
fi

revision=$1
repository=${2:-https://codeberg.org/tiffany/rink.git}
if [[ ! $revision =~ ^[0-9a-f]{40}$ ]]; then
  echo "error: revision must be a full 40-character commit SHA: ${revision}" >&2
  exit 1
fi
if [[ -e $repository ]]; then
  repository="$(cd -- "$(dirname -- "${repository}")" && pwd)/$(basename -- "${repository}")"
fi

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
prefix="vendor/rink-core"
tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT

if [[ -n "$(git -C "${repo_root}" status --porcelain)" ]]; then
  echo "error: working tree must be clean before updating the vendor" >&2
  exit 1
fi

git init --quiet "${tmp}/upstream"
git -C "${tmp}/upstream" fetch --quiet --no-tags "${repository}" "${revision}"
commit="$(git -C "${tmp}/upstream" rev-parse --verify 'FETCH_HEAD^{commit}')"
if [[ $commit != "$revision" ]]; then
  echo "error: fetched ${commit}, expected ${revision}" >&2
  exit 1
fi
git -C "${tmp}/upstream" checkout --quiet --detach "${revision}"

if [[ ! -f "${tmp}/upstream/core/Cargo.toml" ]] ||
  ! grep -qx 'name = "rink-core"' "${tmp}/upstream/core/Cargo.toml"; then
  echo "error: revision does not contain the rink-core crate at core/" >&2
  exit 1
fi
if [[ ! -f "${tmp}/upstream/LICENSE-MPL" ]]; then
  echo "error: revision is missing LICENSE-MPL" >&2
  exit 1
fi

git -C "${tmp}/upstream" subtree split --quiet --prefix=core -b rink-core "${revision}" >/dev/null

cd -- "${repo_root}" || exit 1
before="$(git rev-parse HEAD)"
if [[ -e "${prefix}" || -n "$(git ls-tree -r --name-only HEAD -- "${prefix}")" ]]; then
  git subtree pull --prefix="${prefix}" "${tmp}/upstream" rink-core
else
  git subtree add --prefix="${prefix}" "${tmp}/upstream" rink-core
fi

# The upstream license lives at the repository root, outside core/; keep it
# alongside the vendored crate and record the exact upstream revision.
cp "${tmp}/upstream/LICENSE-MPL" "${prefix}/LICENSE-MPL"
cat >"${prefix}/REVISION" <<EOF
repository = https://codeberg.org/tiffany/rink
revision = ${revision}
EOF

if ! git diff --quiet -- "${prefix}/LICENSE-MPL" "${prefix}/REVISION"; then
  git add "${prefix}/LICENSE-MPL" "${prefix}/REVISION"
  if [[ "$(git rev-parse HEAD)" == "$before" ]]; then
    git commit --quiet -m "Update vendored rink-core to ${revision:0:7}"
  else
    git commit --quiet --amend --no-edit
  fi
fi

echo "vendored rink-core @ ${revision} into ${prefix}"
echo "run \`cargo metadata --format-version 1 >/dev/null\` to refresh Cargo.lock if dependencies changed"
