# Manual Windows upgrade test

Run this on a disposable Windows 11 x64 installation. The live test needs public releases and separate approval to publish. For routine development, run `.\build.ps1` with the offline fixtures in `src/update/`. They use local files and simulated responses.

## 1.1 and later

1. On a clean profile, confirm onboarding opens without update highlights. Upgrade an existing 1.0 installation manually to 1.1 with the same folder and scope. Try both choices for launching after setup. On the first launch offline, verify the highlights appear without installation instructions. Close the app and check that the highlights return. Choose **GOT IT** and confirm that the next launch skips them.
2. For the next release, test **UPDATE NOW** from 1.1 with both user scopes and the portable EXE. Verify the matching download, progress, restart, saved settings, shortcuts, PATH and recording hashes. Start a recording during download and check that the app waits for **RESTART NOW** after export. Repeat with recovery and cleanup in progress.
3. Cancel the all-users permission prompt. Check that the original recorder stays usable. Retry and approve. Confirm setup reopens the app as the original user and cleans up its temporary download. Check for a single launch and the new version's highlights. Verify that a mismatched checksum prevents setup.
4. Check that a startup update offer waits for an idle recorder. Dismiss it for the session, reopen it from the indicator, and test skipping the version. Leave the setup prompt unanswered for 90 seconds. Verify that the recorder becomes usable again and the expired installer cannot proceed.
5. Hold the original executable open in another instance during setup. Confirm setup leaves that instance alone and reopens the unchanged recorder with a failure notice. Close both copies before retrying.

## Prepare the 1.0 channel

1. Build the reviewed `v0.9.0` commit. Check that About and the EXE's file and product versions show `0.9.0`. Check the draft assets against the SHA-256 file.
2. **Publish v0.9.0 as a regular GitHub release.** Drafts and GitHub prereleases are excluded from the normal [latest release endpoint](https://docs.github.com/en/rest/releases/releases#get-the-latest-release). Check the [repository API](https://api.github.com/repos/tpskowski/DUMMY-rec/releases/latest) returns the expected tag.
3. Install `DUMMY-rec.exe` in a writable test folder. Set a favorite, theme, gain, and output folder. Record a sample, wait for export and close. Back up the folder and record the audio file hash. Reopen and check that **? â†’ Check for updates** shows no newer stable release.

## Verify the upgrade

1. Prepare `v1.0.0` with the same workflow and verify both EXEs, checksums and notes. The draft should remain invisible to v0.9.0. After approval, publish it as a regular release and confirm GitHub reports it as latest. This makes v1.0.0 visible to **all** users of the public channel. Use fixtures for pre-launch testing.
2. In v0.9.0, use **? â†’ Check for updates** to bypass the 24-hour cache. Check the indicator, versions, release notes and GitHub link. Try **Remind me later**, then reopen the update. Use a separate copy to verify **Skip version** survives restart.
3. Start recording and confirm **Download & Restart** is disabled. Stop and confirm it stays disabled while exports are pending. Once idle, start the download. If you start a new recording during download, verify it continues and restart requires another click after export.
4. Confirm the app restarts once at `1.0.0`. Compare `Get-FileHash .\DUMMY-rec.exe -Algorithm SHA256` with `DUMMY-rec.exe.sha256`. Verify settings, favorites, original audio hash, recording and playback. Check that no `.dummy-update-*` folder remains and another manual check finds no update.
5. On a disposable copy, disable automatic checks and verify manual checks still work. Disconnect networking and confirm a manual check reports an error while recording remains usable. A read-only installation should offer the GitHub link for manual replacement.

The portable helper retains the backup through the first native frame. If the new process exits before signaling readiness, the helper restores and relaunches the previous version. A stalled process keeps the backup until the process exits or confirms startup. The local `verified_swap_locked_destination_and_failed_restart_rollback` test covers both outcomes with child processes.

If Windows prevents both installation and rollback, close all app instances and retain the update folder. Restore the verified `previous.exe` or download the previous release to the original filename. Leave settings and recordings in place.

## Installer upgrade

On the final page, verify **Launch DUMMY:rec** is checked by default. Leave it checked and click **Finish**. Confirm setup exits and the installed app opens once. Close it before upgrading. On upgrade, uncheck the box and confirm **Finish** leaves the app closed. Silent installs should never launch the app.

On a disposable VM, test each scope separately. Install v0.9.0 in a folder with spaces, verify only Start is checked by default, enable Desktop and PATH, choose a recording folder and check Start, Desktop and `where.exe DUMMY-rec` in a new terminal. For all users, check a second account has independent settings. Verify a pre-existing PATH entry survives uninstall.

Save a recording and a favorite. Confirm setup refuses to replace the running app. Use **View on GitHub**, finish exports, exit and run v1.0.0 setup with the same scope and folder. Check the version in Installed apps, settings, recording hash and a single PATH entry. Uninstall and verify that only setup-created shortcuts and PATH entries disappear and user data remains.
