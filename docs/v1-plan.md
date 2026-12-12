# Proposed v1.0 scope

Aim for a keyboard-only workflow from choosing sources through reopening a saved mix, even when another export is running. Keep interrupted sessions recoverable throughout.

## 1. Prove the recording path first

The automated checks for [recording and recovery #1](https://github.com/tpskowski/DUMMY-rec/issues/1) now cover the following cases. Track [Windows device and endurance checks](recording-tests.md) separately.

- Record and Stop run through the UI with a simulated capture backend and a blocked exporter. A new capture stays live through earlier export successes and failure. The queued WAV and FLAC mixes each contain exactly 12,000 frames at the expected gains.
- Distinct tones identify both channels in WAV, FLAC, MP3 and Opus, with allowances for codec delay and padding.
- A child process exits after publishing the first track. Recovery checks prior output bytes, track timing and markers.

## 2. Make saved audio easy to find

Review the [Recordings #2](https://github.com/tpskowski/DUMMY-rec/issues/2) window alongside [keyboard access #6](https://github.com/tpskowski/DUMMY-rec/issues/6).

- Verify the background scan and search in a large folder, with a recording in progress and an older export queued. Check that newly saved mixes and split files appear without reopening the window.
- Check that cleanup uses the output list saved at export. Move a recovery folder or remove a split mix and truncate the journal. Verify that the sources survive both cases. Older sessions without an output list should still play. Verify that adding an unrelated file after opening the deletion prompt prevents recycling the session.
- Test Tab order, visible focus, keyboard activation and safe dialog cancellation in both recorder layouts and all three themes. Include source selection, gain, mute, transport and finding the saved mix.

## Follow-up work

The output list also supports [transcription export #7](https://github.com/tpskowski/DUMMY-rec/issues/7) once a target tool and format are chosen. For automation, extract job control from `App::launch` and `App::poll_jobs` in `src/main.rs` as part of [shared controls and headless mode #3](https://github.com/tpskowski/DUMMY-rec/issues/3). Prove one session owner and continued export after disconnect before adding the [CLI #4](https://github.com/tpskowski/DUMMY-rec/issues/4) or [API #5](https://github.com/tpskowski/DUMMY-rec/issues/5).

## Windows release checks

Run both test profiles and the installer smoke test. Track real-device results separately for denied microphone access, reconnects, app isolation, Discord restart, known-player media changes and an eight-hour drift and playback check. Follow the [portable and installed upgrade test](upgrade-test.md) with the published v0.9.0 build.
