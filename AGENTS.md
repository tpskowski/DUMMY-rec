# DUMMY:rec

- The Rust/egui recorder uses Windows audio APIs. Keep the legacy `.net-archive/` separate.
- On Windows, run `.\build.ps1` to build and run both debug and release tests.
- On Linux, run `bash build.sh` to cross-compile for Windows x64 with MinGW-w64. Both test suites compile only. See README.md for prerequisites.
- Both scripts check formatting and Clippy, publish `dist/DUMMY-rec.exe`, and clean their own temporary files. Preserve settings and recordings. Never stop a running recorder to replace it.
- Use only the built-in Codex browser for local web previews. If it fails, do not switch browsers.

## Releases and updates

- For every PR to main, increase the `dummy-rec` version in both `Cargo.toml` and `Cargo.lock` above the current base. Use a stable `MAJOR.MINOR.PATCH` with an unused `vMAJOR.MINOR.PATCH` tag. The build generates Windows file and product versions from Cargo.
- Use only https://github.com/tpskowski/DUMMY-rec/releases. Keep both EXE names stable for the README's latest download links. Verify both links after publishing.
- After dependency or font changes, run `python tools/notices.py` with Python 3.10+ and review the generated notices. Release CI runs `--check`. Keep third-party attribution separate from the project’s MIT terms.
- Build the exact release commit from a clean Windows x64 checkout with `.\build.ps1`. Verify the About version and smoke-test recording and export.
- Run `.\build-installer.ps1 -SkipBuild -SmokeTest` immediately after the Windows build. The pinned portable Inno compiler packages the tested EXE with licenses and the `DUMMY-rec.install` marker. Keep installed data in per-user LocalAppData and use setup for installed upgrades.
- For a release PR, add short notes and update instructions in `docs/releases/vMAJOR.MINOR.PATCH.md` matching Cargo. Changes to versioned notes on main trigger `.github/workflows/release.yml` to build a draft targeting the merged commit. Review the draft before publishing. Only push a release tag separately when authorized.
- When handing off a release PR for merge, remind the user that merging creates a draft. After the merge, check the workflow and give the user a direct link to the draft. Remind them to review it and click **Publish release** to make it public and available to the updater.
- Verify the draft notes, `DUMMY-rec.exe`, `DUMMY-rec-Setup.exe`, their SHA-256 files and notices before publishing a regular release to the latest-release channel. Follow [the upgrade test](docs/upgrade-test.md) for v1.0.0.
- Preserve the portable updater's `--updated` startup signal across versions. The previous helper waits for it before releasing the rollback copy. Confirm only after the first native frame.
- Keep checks asynchronous, optional and at most daily on startup. Never restart during capture, recovery or export. Test changes with local fixtures. Keep builds, update cache, settings, recordings and `.net-archive/` out of Git.
