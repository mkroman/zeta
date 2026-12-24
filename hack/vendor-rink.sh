#!/usr/bin/env bash
# Refresh vendor/rink-core from a rink revision.
#
# Usage: hack/vendor-rink.sh <revision> [archive]
#
# <revision> is the full 40-character commit SHA at
# https://codeberg.org/tiffany/rink. [archive] optionally supplies a local
# tarball or alternate URL for that revision (defaults to the Codeberg archive
# URL), which is useful when Codeberg is unavailable.
set -euo pipefail

usage() {
  echo "usage: $0 <revision> [archive]" >&2
  exit 2
}

if [[ $# -lt 1 || $# -gt 2 ]]; then
  usage
fi

revision=$1
archive=${2:-}
if [[ ! $revision =~ ^[0-9a-f]{40}$ ]]; then
  echo "error: revision must be a full 40-character commit SHA: ${revision}" >&2
  exit 1
fi
if [[ -z $archive ]]; then
  archive="https://codeberg.org/tiffany/rink/archive/${revision}.tar.gz"
fi

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
vendor_dir="${repo_root}/vendor/rink-core"
tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT

if [[ $archive == http://* || $archive == https://* ]]; then
  curl -fsSL --retry 3 --retry-delay 2 -o "${tmp}/rink.tar.gz" "${archive}"
else
  cp "${archive}" "${tmp}/rink.tar.gz"
fi

mkdir -p "${tmp}/src"
tar -xzf "${tmp}/rink.tar.gz" -C "${tmp}/src"

crate=""
for candidate in "${tmp}/src"/*/core; do
  if [[ -f "${candidate}/Cargo.toml" ]]; then
    if [[ -n $crate ]]; then
      echo "error: archive contains multiple core/ crates" >&2
      exit 1
    fi
    crate=$candidate
  fi
done
if [[ -z $crate ]]; then
  echo "error: archive does not contain a core/ crate" >&2
  exit 1
fi
if ! grep -qx 'name = "rink-core"' "${crate}/Cargo.toml"; then
  echo "error: archive core/Cargo.toml is not rink-core" >&2
  exit 1
fi

upstream="$(dirname -- "${crate}")"
if [[ ! -f "${upstream}/LICENSE-MPL" ]]; then
  echo "error: archive is missing LICENSE-MPL" >&2
  exit 1
fi

staged="${tmp}/rink-core"
mkdir -p "${staged}"
cp -a "${crate}/." "${staged}/"
cp "${upstream}/LICENSE-MPL" "${staged}/LICENSE-MPL"
cat > "${staged}/REVISION" <<EOF
repository = https://codeberg.org/tiffany/rink
revision = ${revision}
EOF

mkdir -p "${repo_root}/vendor"
rm -rf "${vendor_dir}"
mv "${staged}" "${vendor_dir}"

echo "vendored rink-core @ ${revision} into vendor/rink-core"
echo "run \`cargo metadata --format-version 1 >/dev/null\` to refresh Cargo.lock if dependencies changed"
