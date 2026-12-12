# Proposed v1.0 scope

Aim for a keyboard-only workflow from choosing sources through reopening a saved mix, even when another export is running. Keep interrupted sessions recoverable throughout.

## 1. Prove the recording path first

Start with [recording and recovery tests #1](https://github.com/tpskowski/DUMMY-rec/issues/1). The queue test in `src/recorder.rs` injects a live session and checks the Record label. It already checks equal decoded lengths, but two equally short files would pass.

- Drive Record through the UI with a simulated capture backend and a blocked exporter. Release the older export with both success and failure. Check the new capture stays live and both queued WAVs contain exactly 12,000 frames at the expected gains.
- Extend `src/session/tests.rs` beyond decoding the first channel. Feed distinct left and right signals and check both, accounting for codec padding.
- Interrupt export after one file is published. Restart, recover, and verify prior output bytes, track timing and markers. Bound waits and report the last job state on timeout.

## 2. Make saved audio easy to find

Build the read-only part of [Recordings #2](https://github.com/tpskowski/DUMMY-rec/issues/2) alongside [keyboard access #6](https://github.com/tpskowski/DUMMY-rec/issues/6).

- Start with an asynchronous newest-first list, open file, reveal folder and the existing recovery flow. Refresh on folder change and export completion. Test large folders, missing files and legacy sessions.
- In `src/project.rs`, `scan_recovery` skips completed sessions and `Saved.path` can be a directory for split mixes. Record the relative paths of successfully exported files in optional session metadata. Treat older folders conservatively. Use live job state to distinguish active, queued and saving sessions.
- Test Tab order, visible focus, keyboard activation and safe dialog cancellation in both recorder layouts and all three themes. Include source selection, gain, mute, transport and finding the saved mix. Defer deletion until file ownership and session locking can be verified at deletion time.

## Follow-up work

The output list also supports [transcription export #7](https://github.com/tpskowski/DUMMY-rec/issues/7) once a target tool and format are chosen. For automation, extract job control from `App::launch` and `App::poll_jobs` in `src/main.rs` as part of [shared controls and headless mode #3](https://github.com/tpskowski/DUMMY-rec/issues/3). Prove one session owner and continued export after disconnect before adding the [CLI #4](https://github.com/tpskowski/DUMMY-rec/issues/4) or [API #5](https://github.com/tpskowski/DUMMY-rec/issues/5).

## Windows release checks

Run both test profiles and the installer smoke test. Track real-device results separately for denied microphone access, reconnects, app isolation, Discord restart, known-player media changes and an eight-hour drift and playback check. Follow the [portable and installed upgrade test](upgrade-test.md) with the published v0.9.0 build.
