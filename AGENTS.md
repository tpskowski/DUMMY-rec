# DUMMY:rec

- The Rust/egui recorder uses Windows audio APIs. Keep the legacy `.net-archive/` separate.
- On Windows, run `.\build.ps1` to build and run both debug and release tests.
- On Linux, run `bash build.sh` to cross-compile for Windows x64 with MinGW-w64. Both test suites compile only. See README.md for prerequisites.
- Both scripts check formatting and Clippy, publish `dist/DUMMY-rec.exe`, and clean their own temporary files. Preserve settings and recordings. Never stop a running recorder to replace it.
- Use only the built-in Codex browser for local web previews. If it fails, do not switch browsers.

## Releases and updates

- Use only https://github.com/tpskowski/DUMMY-rec/releases. Match the tag (`v0.9.0`) to `Cargo.toml` and `Cargo.lock` (`0.9.0`). The build generates Windows file and product versions from Cargo.
- After dependency or font changes, run `python tools/notices.py` with Python 3.10+ and review the generated notices. Release CI runs `--check`. Keep third-party attribution separate from the project’s MIT terms.
- Build the exact release commit from a clean Windows x64 checkout with `.\build.ps1`. Verify the About version and smoke-test recording and export.
- Run `.\build-installer.ps1 -SkipBuild -SmokeTest` immediately after the Windows build. The pinned portable Inno compiler packages the tested EXE with licenses and the `DUMMY-rec.install` marker. Keep installed data in per-user LocalAppData and use setup for installed upgrades.
- Push a tag only when authorized. `.github/workflows/release.yml` creates a draft with `DUMMY-rec.exe`, `DUMMY-rec-Setup.exe`, their SHA-256 files and notices. Verify notes and hashes before publishing. Publish v0.9.0 as a regular release for the latest-release channel. Follow [the upgrade test](docs/upgrade-test.md) for v1.0.0.
- Preserve the portable updater's `--updated` startup signal across versions. The previous helper waits for it before releasing the rollback copy. Confirm only after the first native frame.
- Keep checks asynchronous, optional and at most daily on startup. Never restart during capture, recovery or export. Test changes with local fixtures. Keep builds, update cache, settings, recordings and `.net-archive/` out of Git.
