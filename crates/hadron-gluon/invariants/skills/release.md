---
name: release
description: Execute project release procedure (updating CHANGELOG, bumping version, merging main, tagging, and pushing)
---

# Release Procedure

Execute the repository release workflow strictly following instructions in `.hadron/nucleus/release.md`.

## Procedure Steps:
1. **Pre-flight Check:** Verify working tree is clean, up-to-date with `origin/main`, and zero `.hadron/` files are tracked (`test -z "$(git ls-files .hadron)"`). Run a read-only dependency & security advisory check (e.g. `cargo audit` / `cargo update --dry-run` or ecosystem equivalent) to flag critical CVEs or major upstream lag in the release report — **never** auto-bump dependencies inside `/release` (route actual bumps through `/upgrade` or `/evolve` first so releases stay deterministic).
2. **Documentation & Changelog:** Audit and update project documentation (`docs/`, `README.md`, command references) to reflect all commits in `origin/main..HEAD`. Update `docs/CHANGELOG.md` (`## [X.Y.Z] - YYYY-MM-DD`), update in-app `RELEASES` in `crates/hadron-chamber/src/app/render/releases.rs`, and bump project version in workspace manifests (`Cargo.toml`, `Cargo.lock`).
3. **Mandatory Post-Edit Full Verification Gate:** Run AFTER editing `releases.rs`, `Cargo.toml`, and `docs/` (never rely on a single filtered test):
   - `cargo test -p hadron --features gui --lib`
   - `cargo test -p hadron --no-default-features --lib`
   - `cargo test --workspace`
   - `bash scripts/check-windows.sh`
   - `bash tests/test_install_script.sh && bash tests/test_install_ps1.sh`
4. **Commit Prep:** Commit version bump, changelog, documentation updates, and `releases.rs` with commit message `chore(release): prepare vX.Y.Z`. Assert zero `.hadron/` or internal plan/spec files are in `origin/main..HEAD`.
5. **Tagging with Full Notes:** Create annotated release tag `vX.Y.Z` on HEAD using `--cleanup=verbatim` (preserving `###` headings) with the complete changelog body from `docs/CHANGELOG.md`:
   ```bash
   git tag -a --cleanup=verbatim -m "Hadron vX.Y.Z

$(python3 -c 'import re; c=open("docs/CHANGELOG.md").read(); m=re.search(r"^## \[v?X\.Y\.Z\].*?\n(.*?)(?=^## \[|\Z)", c, re.S|re.M); print(m.group(1).strip() if m else "")')" vX.Y.Z HEAD
   ```
6. **Push:** Push current worktree commit to remote `main` branch (`git push origin HEAD:main`) and push release tag (`git push origin vX.Y.Z`).
7. **CI-Gated GitHub Release Publication & Non-Blocking Post-Push Verification:** Do **NOT** run `gh release create` manually at tag-push time. The `publish-release` job in `.github/workflows/release.yml` (`needs: build-release`) automatically creates `Hadron vX.Y.Z` with `docs/CHANGELOG.md` notes and attaches all archives only after all 4 platform builds succeed. Immediately verify the triggered `CI` and `Release Binaries` runs via non-blocking snapshots (`gh run list -L 5` and `gh run view <run-id>`). **NEVER** run blocking `gh run watch` inside a quark turn — GitHub CI/release builds take 15–28 minutes and will trip `agy --print-timeout 29m`, stranding the turn and stalling orchestration.
