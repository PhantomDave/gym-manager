# CLAUDE.md

The instructions for this repository live in **[AGENTS.md](AGENTS.md)**, which
applies to Claude and to any other agent working here. Read it before touching
anything.

This file exists because Claude Code loads `CLAUDE.md` automatically; keeping
the rules in one place stops the two copies from drifting apart.

The three that cause the most damage when missed:

1. **Verify the artifact, not a surrogate.** `bun run smoke` boots `dist/` in
   WebKitGTK, the engine that ships. A Chromium tab proves only that Chromium is
   happy — that is how a black window reached the desk.
2. **Never push to `main`.** Branch, pull request, review the diff, merge only
   on green.
3. **Say what you did not verify.** That half is usually the one that matters.

The reasoning behind every rule is in [DECISIONS.md](DECISIONS.md).

## Releasing

Full text in [README.md](README.md#releasing); this is the short version so it
need not be re-read each time. Releases are tag-driven and **never skip the PR**.

1. **Bump the version on a branch**, in both `src-tauri/Cargo.toml` and
   `src-tauri/tauri.conf.json` (CI's "version consistency" job fails if they
   differ), then refresh the lockfile with `cd src-tauri && cargo check` so
   `Cargo.lock` carries the new `gym-manager` version. Patch bumps so far
   (0.2.x). PR title: `Bump version to X.Y.Z`.
2. **Merge that PR on green CI**, then update `main` locally.
3. **Tag the merge commit and push the tag:** `git tag vX.Y.Z && git push origin vX.Y.Z`.
   The tag must equal the manifest version or the workflow fails.
4. **`.github/workflows/release.yml` builds** the `.deb`, AppImage, Windows
   installer and macOS dmg and opens a **draft** release with `latest.json`
   for the in-app updater (it needs the `TAURI_SIGNING_PRIVATE_KEY` secret).
5. **Promoting the draft is a human step:** `gh release edit vX.Y.Z --draft=false`.
   It is what puts the update in front of every installed app
   (`/releases/latest` never serves a draft). The Windows, macOS and AppImage
   bundles have never been run on real hardware — do not promote without the
   user's explicit go-ahead, and say that out loud when asking.
