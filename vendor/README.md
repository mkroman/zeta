# Vendored dependencies

- `rink-core/` — the upstream `core/` crate from
  <https://codeberg.org/tiffany/rink>, vendored with `git subtree` from the
  upstream `core/` history at the revision recorded in `rink-core/REVISION`.
  Licensed MPL-2.0 (`rink-core/LICENSE-MPL`).

To update the vendored revision:

```sh
hack/vendor-rink.sh <40-character-commit-sha> [repository]
```

The script fetches the upstream repository, splits out its `core/` history,
and updates `vendor/rink-core/` with `git subtree pull`. The optional
`repository` can be a local path or alternate git URL containing that revision
when Codeberg is unavailable. The script updates `REVISION` and `LICENSE-MPL`
in the same commit; then refresh `Cargo.lock` if the crate's dependencies
changed (`cargo metadata --format-version 1 >/dev/null`) and run the workspace
tests.
