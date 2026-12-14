#!/usr/bin/env bash
# Publishes treetop <version> for Windows from this machine, for `treetop
# update` (U) to install: bumps Cargo.toml, tests, builds the release exe,
# packages it with its SHA-256 and publishes it as a GitHub release with gh.
#
#   scripts/release.sh 0.1.99
set -euo pipefail

repo=peyton-endo/treetop
version=${1:?usage: scripts/release.sh <version>, such as 0.1.99}
version=${version#v}
tag="v$version"
cd "$(git rev-parse --show-toplevel)"

if [ -n "$(git status --porcelain)" ]; then
  echo "commit or stash your changes first" >&2
  exit 1
fi
if gh release view "$tag" --repo "$repo" >/dev/null 2>&1; then
  echo "$tag is already released" >&2
  exit 1
fi

sed -i "/^\[workspace.package\]/,/^\[/s/^version = \".*\"/version = \"$version\"/" Cargo.toml
cargo update -q -w --offline
(cd web && npm ci && npm run build)
cargo test --workspace --locked
cargo build --release --locked

name="treetop-$tag-windows-amd64.tar.gz"
# Relative, since GNU tar reads a C: path as a remote host.
dist=target/dist
rm -rf "$dist" && mkdir -p "$dist"
tar czf "$dist/$name" -C target/release treetop.exe
(cd "$dist" && sha256sum "$name" > "$name.sha256")

git add Cargo.toml Cargo.lock
git commit -q -m "chore: release $version"
git push -q
gh release create "$tag" "$dist/$name" "$dist/$name.sha256" \
  --repo "$repo" --target "$(git rev-parse HEAD)" --generate-notes
git fetch -q --tags
echo "released $tag: U in treetop installs it"
