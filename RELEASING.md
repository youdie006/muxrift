# Releasing

Run these steps from the repository root, in order:

1. Bump the version in `Cargo.toml` and refresh `Cargo.lock` with `cargo check`.
   Set the same version in `npm/package.json`, in `version` and in all three
   `optionalDependencies`, then run `cargo test --all-targets` and
   `node --test npm/`.
2. Rename `## Unreleased` in `CHANGELOG.md` to `## <version> - <date>`
   (for example, `## 0.1.0 - 2026-12-21`), keeping the release notes underneath.
3. Commit the version and changelog changes.
4. Tag the commit with `git tag v<version>`.
5. Push the tag with `git push origin v<version>`.
6. Wait for the Release workflow to finish and verify the GitHub release has
   all three archives, their SHA-256 files, and the changelog notes.
7. Run `node npm/publish.mjs` to publish the npm packages. Optionally inspect
   `node npm/publish.mjs --dry-run` first; it packs into `npm/build` without
   publishing or changing `npm/package.json`.

A tag without matching, nonempty changelog notes fails before any builds.
Follow the workflow's rename instruction, commit the correction, and re-tag.
