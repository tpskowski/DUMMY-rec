# Recording verification on Windows 11 x64

Run `.\build.ps1` for the debug and release suites. The automated checks use simulated sources and temporary session folders. The accelerated eight-hour queue test measures packet timing and process memory without real-time capture, device I/O or a full export.

## Media integration

Run these tests separately on an interactive desktop. The access check can pass with zero sessions. For the player check, play one track in Spotify, set the exact title Windows displays, and keep it playing until the test finishes.

```powershell
cargo test --locked windows_media_access -- --ignored --nocapture
$env:DUMMY_REC_TEST_TITLE = 'Exact track title'
cargo test --locked windows_known_player -- --ignored
Remove-Item Env:DUMMY_REC_TEST_TITLE
```

The second check requires a single matching playing session and compares its title. For a separate end-to-end check, select Spotify alone, enable media splitting, change tracks once, then stop and listen to both mixes. Check the titles, order and cut timing against the session journal.

## Device checks

Use a dedicated test profile and an empty output folder. Record only consented test audio. Note the commit, Windows build, device names, driver versions, sample rates, formats and result of each check. Restore the original permission and device settings afterward.

| Exercise | What to verify |
| --- | --- |
| Deny desktop microphone access in Windows privacy settings. Start with a mic and a working app source. | The microphone shows a problem and the app track still records. Restore access and verify a new recording has mic audio. |
| Disconnect a selected USB microphone while the app source plays. Reconnect it after ten seconds. | The app stays continuous. Check the mic gap, reconnection, timing and connection count in the journal. |
| Stop preview, then separately stop a recording. | The mic activity indicator clears when no other client is using it. Reopen the mic in another recorder and verify it works. |
| Play distinct tones in two applications. Record just one, then record both as separate tracks. | Listen for leaks from the unselected app and verify each stem contains only its own tone. Disable full output for this check. |
| Restart Discord during a consented test call with a second source running. | The second source continues. Verify Discord audio returns after rejoining and stays aligned with the other source. |

## Eight-hour recording

1. Use two independent sources, such as a playback device and a microphone hearing the same test pulses. Keep the machine awake and use a pulse every minute. Record separate FLAC tracks and a mix. Allow about 5.53 GB per eight-hour stereo PCM stream at 48 kHz, plus mix scratch space, exports and free-space margin.
2. Log private bytes and disk write throughput in Windows Performance Monitor at one-minute intervals. Note available disk space, overruns, device reconnects and any sleep events. Keep the recorder open through export.
3. Compare the mic-to-playback pulse offset near the beginning, middle and end. Subtract the initial offset to report drift in milliseconds. Compare decoded track lengths against the session frame count. Listen to the beginning, middle and end of each output and check for gaps or corruption.
4. Record elapsed time, drift, peak and final private bytes, sustained write rate, export duration and playback results. Keep user audio, session logs and performance traces out of Git.
