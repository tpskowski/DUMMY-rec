<img src="assets/dummy-rec.svg" width="80" height="80" alt="DUMMY:rec plug">

# DUMMY:rec

![DUMMY:rec recording Spotify, a microphone, and Discord with live waveforms and a mix equalizer](assets/dummy-rec-demo.gif)

Record microphones, individual apps, or full system audio on Windows 11 x64. DUMMY:rec saves a stereo mix and optional synchronized tracks locally.

## Install

**[Download installer](https://github.com/tpskowski/DUMMY-rec/releases/latest/download/DUMMY-rec-Setup.exe)** · **[Download portable EXE](https://github.com/tpskowski/DUMMY-rec/releases/latest/download/DUMMY-rec.exe)**

Both links download the latest stable build for Windows 11 x64. See [release notes and SHA-256 checksums](https://github.com/tpskowski/DUMMY-rec/releases/latest) or [older versions](https://github.com/tpskowski/DUMMY-rec/releases).

- **Installer** — Run `DUMMY-rec-Setup.exe` for yourself or choose all users with administrator approval. Choose the install folder and initial recording folder. The Start menu shortcut is checked by default. Desktop and PATH are optional. PATH lets you launch the GUI with `DUMMY-rec` in a new terminal. System PATH requires a folder under Program Files.
- **Portable** — Save `DUMMY-rec.exe` in a writable folder and run it there. Settings and recordings stay beside it by default.

Installed copies keep `settings.json` and the default `Recordings\` under `%LOCALAPPDATA%\DUMMY-rec\` for each user. A custom recording folder applies to new profiles only. Uninstall from Windows **Installed apps** to leave that data intact. Portable settings stay separate.

## Record

1. Open DUMMY:rec. The default microphone is ready. Choose **+ Add source** to add an app, another mic, or a playback device.
2. Use **Preview mix** to check levels without saving audio. Adjust gain and mute in **Timeline**, or switch to **Compact** for a smaller window.
3. Click **Record**. You can pause, resume, and add or remove sources mid-session.
4. Click **Stop**. Exports run in the background, so you can start another recording. The **Saved** notification shows the file path.

**Full output** captures everything playing on that device. Adding the same app separately can double its audio. Record only with permission.

## Files and settings

- **Settings → Output settings** controls the folder and formats. Defaults are a 192 kbps MP3 mix and one 48 kHz stereo FLAC per source. WAV and Opus are also available.
- After an interruption, use **Recover** to export available audio. If source files are missing, **Partial recovery** lists them and asks before replacing them with silence. Original audio files are kept.

## Media splitting

Select **one app as the only source**, then choose **Settings → Output settings → When media changes → Split into separate files**. After **Stop**, DUMMY:rec exports a numbered mix file for each detected title or artist change. Titles appear in filenames and the local session log. Separate source tracks stay continuous. Choose **Add marker** to flag changes without splitting the mix.

DUMMY:rec checks Windows media metadata about once a second, so cuts can be late. Missing titles, identical title and artist pairs, or multiple playing sessions in one app can prevent splits. Manual markers never split files.

## Updates and privacy

At startup, DUMMY:rec checks [GitHub Releases](https://github.com/tpskowski/DUMMY-rec/releases) at most once every 24 hours. Disable this in **Settings** or check manually under **? → Check for updates**. A dot beside **?** means a newer stable version is available.

For installed copies, choose **View on GitHub**, finish exports, close the app and run the new setup in the same folder. For portable copies, **Download & Restart** verifies the EXE against its SHA-256 checksum and waits for an idle recorder. If a recording starts during download, choose **Restart now** after export. Read-only installs require manual replacement. Keep the filename `DUMMY-rec.exe`.

GitHub receives normal HTTPS requests. DUMMY:rec sends no telemetry, tokens, recordings, or settings. Release metadata is cached locally. The checksum detects corruption. Both files come from the same release and the EXE is currently unsigned.

## Development

See the [proposed v1.0 plan](docs/v1-plan.md). Each pull request to `main` must increase the `dummy-rec` version in both `Cargo.toml` and `Cargo.lock`. Choose a stable `MAJOR.MINOR.PATCH` with an unused `vMAJOR.MINOR.PATCH` tag. The **Release version** check runs before merge. Pushing the matching tag after merge creates a draft release.

See the [upgrade test](docs/upgrade-test.md) for release verification. The Rust app uses egui and Windows WASAPI. Run the build from the project root with stable Rust, rustfmt, and Clippy.

| Host | Command | Requirements |
| --- | --- | --- |
| Windows x64 | `.\build.ps1` | MSVC Rust toolchain, Visual Studio C++ Build Tools, Windows SDK |
| Windows installer | `.\build-installer.ps1 -SmokeTest` | Windows build tools above, rust-docs and internet for the pinned Inno Setup compiler |
| Linux | `bash build.sh` | MinGW-w64 and the Rust Windows GNU target |

The installer script builds both EXEs and their SHA-256 files. Use `-SkipBuild` only immediately after a fresh Windows build.

The Windows and Linux builds check formatting, run Clippy, publish `dist/DUMMY-rec.exe`, and clean up temporary files. Windows runs debug and release tests. Linux cross-compiles the app and both test suites for Windows.

For Debian or Ubuntu with rustup, install the prerequisites once.

```bash
sudo apt update
sudo apt install build-essential gcc-mingw-w64-x86-64 binutils-mingw-w64-x86-64
rustup target add x86_64-pc-windows-gnu
rustup component add rustfmt clippy
```

## License

All original DUMMY:rec code was generated by AI. The project claims no copyright in that code. To the extent the project holds any rights in its code or documentation, it grants permission under the [MIT License](LICENSE).

Third-party components, including [EVA-UI](https://www.ff.bio/ui/evangelion) by Soham Waychal, fonts and Rust libraries, retain their own copyrights and licenses. See [Third-party notices](THIRD-PARTY-NOTICES.txt) or **? → Third-party notices** in the app.
