use super::*;
use crate::session::tests::{
    Temp, assert_stereo, decode, decode_interleaved, signal, stereo, wait_for_stop, wait_frames,
};

fn options(temp: &Temp) -> Settings {
    Settings {
        folder: temp.0.clone(),
        ..Default::default()
    }
}

#[test]
fn stereo_partial_frame_roundtrip() {
    let temp = Temp::new();
    let path = temp.0.join("source");
    let pcm = stereo(12137);
    fs::write(&path, &pcm).unwrap();
    for format in [Format::Flac, Format::Wav, Format::Opus, Format::Mp3] {
        let dest = temp.0.join(format!("test.{}", format.ext()));
        format
            .write(
                File::open(&path).unwrap(),
                ExportFile::new(File::create_new(&dest).unwrap(), &temp.0),
                192,
            )
            .unwrap();
        if format == Format::Opus {
            let mut reader = opus_pure::OggOpusReader::new(File::open(dest).unwrap()).unwrap();
            let mut trim = opus_pure::Trim::new(reader.head(), 48000, 2).unwrap();
            let mut decoder = rusty_opus::OpusDecoder::new(48000, 2).unwrap();
            let mut block = [0.; 1920];
            let mut decoded = Vec::new();
            for packet in reader.packets() {
                let packet = packet.unwrap();
                let n = decoder.decode(&packet.data, 960, &mut block).unwrap();
                decoded.extend_from_slice(trim.keep(&packet, &block[..n * 2]));
            }
            assert_eq!(decoded.len(), 12137 * 2);
            assert_stereo(&decoded[4000..22000]);
        } else {
            let samples = decode_interleaved(&dest, 2);
            if format == Format::Mp3 {
                assert_eq!(samples.len() % 2, 0);
                assert!((12137..=12137 + 3 * 1152).contains(&(samples.len() / 2)));
                assert_stereo(&samples[4000..22000]);
            } else {
                assert_eq!(samples.len(), 12137 * 2);
                for (sample, bytes) in samples.iter().zip(pcm.as_chunks::<2>().0) {
                    assert_eq!((sample * 32768.).round() as i16, i16::from_le_bytes(*bytes));
                }
            }
        }
    }
}

#[test]
fn pause_markers_sleep_and_resume() {
    let mut p = Position::default();
    assert_eq!(p.pause(10_000_000), 10_000_000);
    assert_eq!(p.advance(100_000_000), 10_000_000);
    assert!(p.paused);
    assert_eq!(p.pause(110_000_000), 10_000_000);
    assert_eq!(p.advance(120_000_000), 20_000_000);
    assert_eq!(p.advance(300_000_000), 20_000_000);
    assert_eq!(p.sleeps, 2);
    let (live, rx) = Live::new(&Settings::default());
    live.clock.start.set(Instant::now()).unwrap();
    live.pause().unwrap();
    assert!(live.clock.packet(0).is_none());
    live.mark().unwrap();
    live.pause().unwrap();
    let events: Vec<_> = rx.try_iter().collect();
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].0, events[1].0);
    assert_eq!(events[1].0, events[2].0);
    assert_eq!(events[1].1, "marker");
    assert!(live.clock.packet(0).is_none());
    assert!(live.clock.packet(live.clock.ticks()).is_some());
}

#[test]
fn recovery_locks_and_pads_uneven_files_without_overwriting() {
    let temp = Temp::new();
    let mut settings = options(&temp);
    settings.tracks.push(Track::new(Source::Discord, "Discord"));
    settings.mix_format = Format::Wav;
    let dir = session::reserve(&temp.0).unwrap();
    let manifest = Manifest {
        spans: Vec::new(),
        options: settings,
        frames: 15000,
        complete: false,
        published: None,
    };
    atomic_json(&dir.join("session.json"), &manifest).unwrap();
    let mut short = signal(4800, 2);
    short.push(13);
    fs::write(raw(&dir, 0), &short).unwrap();
    fs::write(raw(&dir, 1), signal(13000, 2)).unwrap();
    fs::write(dir.join("mix.wav"), b"original").unwrap();
    assert_eq!(pending(&temp.0).as_slice(), std::slice::from_ref(&dir));
    assert!(
        dir.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("DUMMY-rec-")
    );
    let previous = temp.0.join("DUMMY-REC-123-0");
    fs::rename(&dir, &previous).unwrap();
    let dir = previous;
    assert_eq!(pending(&temp.0).as_slice(), std::slice::from_ref(&dir));
    let legacy = temp.0.join("AbNaW-123-0");
    fs::rename(&dir, &legacy).unwrap();
    let dir = legacy;
    assert_eq!(pending(&temp.0).as_slice(), std::slice::from_ref(&dir));
    let guard = lock(&dir).unwrap();
    assert!(recover(&dir).unwrap_err().contains("already"));
    drop(guard);
    let mix = recover(&dir).unwrap();
    let a = decode(&mix.with_file_name("01-Default microphone.flac"), 2);
    let b = decode(&mix.with_file_name("02-Discord.flac"), 2);
    assert_eq!(a.len(), 15000);
    assert!(a[4800..].iter().all(|x| *x == 0.));
    assert_eq!(b.len(), 15000);
    assert_eq!(decode(&mix, 2).len(), 15000);
    assert_eq!(fs::read(raw(&dir, 0)).unwrap(), short);
    assert_eq!(fs::read(dir.join("mix.wav")).unwrap(), b"original");
    assert!(pending(&temp.0).is_empty());
    assert!(recover(&dir).is_err());
}

fn fake(s: &mut session::Capture, key: Source) -> Result<(), String> {
    s.started(2);
    s.status.connections.fetch_add(1, Relaxed);
    let start = match key {
        Source::Input(_) => 0,
        Source::App(_) | Source::Chrome | Source::Spotify | Source::Firefox => 2_500_000,
        Source::Output(_) => 5_000_000,
        Source::Discord => 7_500_000,
    };
    s.packet(Some(start), false, &signal(12000, 2));
    Ok(())
}
#[test]
fn four_sources_default_exports_settings_and_mix_only() {
    let temp = Temp::new();
    let mut settings = options(&temp);
    settings.tracks.extend([
        Track::new(Source::App("example.exe".into()), "Example"),
        Track::new(Source::Output(Some("device".into())), "Speakers"),
        Track::new(Source::Discord, "Discord"),
    ]);
    settings.tracks[1].muted = true;
    let path = temp.0.join("settings.json");
    settings.save(&path).unwrap();
    let mut restored: Settings = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(restored.tracks[2].source, settings.tracks[2].source);
    assert!(restored.tracks[1].muted);
    let (live, events) = Live::new(&restored);
    // Synthetic packets span exactly one second, regardless of worker scheduling.
    live.clock.fixed_ticks.set(10_000_000).unwrap();
    live.mark().unwrap();
    let mix = run(restored.clone(), live, events, fake, |_| Ok(u64::MAX)).unwrap();
    let audio = decode(&mix, 2);
    assert!(audio.len() >= 48000);
    assert!(audio[16000..22000].iter().all(|x| x.abs() < 0.001));
    for start in [4000, 28000, 40000] {
        assert!(audio[start..start + 5000].iter().any(|x| x.abs() > 0.07));
    }
    for (i, t) in restored.tracks.iter().enumerate() {
        let track = decode(
            &mix.with_file_name(format!("{:02}-{}.flac", i + 1, t.label)),
            2,
        );
        assert_eq!(track.len(), 48000);
        for (j, part) in track.chunks(12000).enumerate() {
            assert_eq!(part.iter().any(|x| x.abs() > 0.2), i == j && i != 1);
        }
    }
    assert!(
        fs::read_to_string(mix.with_file_name("events.jsonl"))
            .unwrap()
            .contains("marker")
    );
    let original = fs::read(&mix).unwrap();
    restored.keep = false;
    restored.mix_format = Format::Opus;
    restored.save(&path).unwrap();
    let (live, events) = Live::new(&restored);
    live.clock.fixed_ticks.set(10_000_000).unwrap();
    let other = run(restored, live, events, fake, |_| Ok(u64::MAX)).unwrap();
    assert_ne!(mix, other);
    assert!(other.exists());
    assert_eq!(fs::read(mix).unwrap(), original);
    assert!(!other.with_file_name("01-Default microphone.flac").exists());
    assert!(!raw(other.parent().unwrap(), 0).exists());
}

#[test]
fn bad_destination_prevents_capture() {
    let temp = Temp::new();
    let mut cfg = options(&temp);
    cfg.folder = temp.0.join("file");
    fs::write(&cfg.folder, b"keep").unwrap();
    let (live, events) = Live::new(&cfg);
    let result = capture(
        cfg.clone(),
        live.clone(),
        events,
        |_, _| panic!("capture started"),
        |_| panic!("unexpected preflight"),
    );
    assert!(result.is_err());
    assert!(live.directory.get().is_none());
    assert_eq!(fs::read(cfg.folder).unwrap(), b"keep");
}

#[test]
fn short_recording_flushes_even_without_a_full_mp3_frame() {
    let temp = Temp::new();
    let cfg = options(&temp);
    let (live, events) = Live::new(&cfg);
    live.clock.fixed_ticks.set(0).unwrap();
    let path = run(
        cfg,
        live,
        events,
        |s, _| {
            s.started(2);
            s.status.connections.store(1, Relaxed);
            s.packet(Some(0), false, &signal(479, 2));
            Ok(())
        },
        |_| Ok(u64::MAX),
    )
    .unwrap();
    let audio = decode(&path, 2);
    assert!(audio.iter().any(|v| v.abs() > 0.1));
    assert!((479..=479 + 3 * 1152).contains(&audio.len()));
}

#[test]
fn low_space_preflight_and_post_capture_retention() {
    let temp = Temp::new();
    let cfg = options(&temp);
    let (live, rx) = Live::new(&cfg);
    let err = run(cfg.clone(), live, rx, |_, _| panic!("started"), |_| Ok(12)).unwrap_err();
    assert!(err.contains("256 MiB"));
    let (live, rx) = Live::new(&cfg);
    let err = run(cfg, live, rx, fake, |dir| {
        Ok(if raw(dir, 0).exists() { 0 } else { u64::MAX })
    })
    .unwrap_err();
    assert!(err.contains("256 MiB"));
    let dirs = pending(&temp.0);
    assert_eq!(dirs.len(), 1);
    assert_eq!(fs::read(raw(&dirs[0], 0)).unwrap(), signal(12000, 2));
}

fn pair(temp: &Temp) -> Settings {
    let mut cfg = options(temp);
    cfg.tracks.push(Track::new(Source::Discord, "Discord"));
    cfg
}
#[test]
fn full_scale_stereo_mix_preserves_channels_and_headroom() {
    let temp = Temp::new();
    let mut settings = pair(&temp);
    settings.mix_format = Format::Wav;
    let dir = session::reserve(&temp.0).unwrap();
    let bytes = |v: &[i16]| v.iter().flat_map(|s| s.to_le_bytes()).collect::<Vec<_>>();
    fs::write(raw(&dir, 0), bytes(&[32767, -32768, 12000, -12000])).unwrap();
    fs::write(raw(&dir, 1), bytes(&[32767, -32768, -12000, 4000])).unwrap();
    let mut manifest = Manifest {
        spans: Vec::new(),
        options: settings,
        frames: 2,
        complete: false,
        published: None,
    };
    let mix = finish(&dir, &mut manifest, None).unwrap().path;
    assert_eq!(
        &fs::read(mix).unwrap()[44..],
        bytes(&[32767, -32768, 0, -4000])
    );
}
#[test]
fn retry_after_unavailable_device_and_discord_restart() {
    let temp = Temp::new();
    let cfg = pair(&temp);
    let (live, rx) = Live::new(&cfg);
    let path = run(
        cfg,
        live.clone(),
        rx,
        |s, key| {
            s.started(2);
            let mut attempt = 0;
            windows::retry(
                s,
                |s| {
                    attempt += 1;
                    if attempt == 2 {
                        return Err("device disconnected".into());
                    }
                    if attempt == 3 {
                        return Ok(());
                    }
                    let second = attempt == 4;
                    s.status.connections.fetch_add(1, Relaxed);
                    s.packet(
                        Some(if second { 10_000_000 } else { 0 }),
                        false,
                        &signal(24000, 2),
                    );
                    if second && key == Source::Discord {
                        s.status.stop.store(true, Relaxed);
                    }
                    if second {
                        wait_for_stop(&s.status);
                    }
                    Ok(())
                },
                || {},
            );
            Ok(())
        },
        |_| Ok(u64::MAX),
    )
    .unwrap();
    let audio = decode(&path.with_file_name("02-Discord.flac"), 2);
    let peak = |i: usize| {
        audio[i..i + 12000]
            .iter()
            .map(|v| v.abs())
            .fold(0f32, f32::max)
    };
    assert!(peak(5000) > 0.3 && peak(30000) < 0.001 && peak(54000) > 0.3);
    assert_eq!(live.statuses()[1].connections.load(Relaxed), 2);
}
#[test]
fn missing_discord_is_silent_and_mic_gain_mute_are_sampled() {
    let temp = Temp::new();
    let mut cfg = pair(&temp);
    cfg.track_format = Format::Mp3;
    let (live, rx) = Live::new(&cfg);
    let path = run(
        cfg,
        live.clone(),
        rx,
        |s, key| {
            s.started(2);
            if key == Source::Discord {
                let start = Instant::now();
                windows::retry(
                    s,
                    |source| {
                        assert!(
                            start.elapsed() < Duration::from_secs(10),
                            "Discord still retrying at {} frames",
                            source.status.frames.load(Relaxed)
                        );
                        Ok(())
                    },
                    || thread::sleep(Duration::from_millis(1)),
                );
                return Ok(());
            }
            s.status.connections.fetch_add(1, Relaxed);
            s.packet(Some(0), false, &signal(24000, 2));
            s.status.controls.muted.store(true, Relaxed);
            s.packet(Some(5_000_000), false, &signal(24000, 2));
            s.status.controls.muted.store(false, Relaxed);
            s.status.controls.gain.store(50, Relaxed);
            s.packet(Some(10_000_000), false, &signal(24000, 2));
            Ok(())
        },
        |_| Ok(u64::MAX),
    )
    .unwrap();
    assert_eq!(
        live.statuses()[0].epoch.get(),
        live.statuses()[1].epoch.get()
    );
    assert_eq!(live.statuses()[1].connections.load(Relaxed), 0);
    let a = decode(&path.with_file_name("01-Default microphone.mp3"), 2);
    let b = decode(&path.with_file_name("02-Discord.mp3"), 2);
    let mix = decode(&path, 2);
    assert_eq!(a.len(), b.len());
    assert_eq!(a.len(), mix.len());
    assert!(b.iter().all(|x| x.abs() < 0.001));
    let rms = |data: &[f32], part: usize| {
        let start = part * 24000 + 4000;
        (data[start..start + 16000]
            .iter()
            .map(|x| x * x)
            .sum::<f32>()
            / 16000.)
            .sqrt()
    };
    assert!(rms(&a, 0) > 0.25 && rms(&a, 1) < 0.001);
    assert!((rms(&a, 2) / rms(&a, 0) - 0.5).abs() < 0.05);
    for i in 0..3 {
        assert!((rms(&mix, i) - 0.5 * rms(&a, i)).abs() < 0.03);
    }
}
#[test]
fn discard_after_writer_failure_removes_session() {
    let temp = Temp::new();
    let settings = options(&temp);
    let (live, events) = Live::new(&settings);
    let worker_live = live.clone();
    let worker = thread::spawn(move || {
        capture(
            settings,
            worker_live,
            events,
            |s, _| {
                s.started(2);
                s.packet(Some(0), false, &signal(480, 2));
                wait_for_stop(&s.status);
                Err("simulated device failure while draining".into())
            },
            |_| Ok(u64::MAX),
        )
    });
    wait_frames(&live.statuses()[0], 480);
    live.discard();
    assert!(worker.join().unwrap().unwrap().is_none());
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);
}

#[test]
fn discard_after_disk_error_and_locked_audio_does_not_skip_other_files() {
    use std::os::windows::fs::OpenOptionsExt;
    let temp = Temp::new();
    let settings = options(&temp);
    let (live, events) = Live::new(&settings);
    live.discard();
    assert!(
        capture(settings, live, events, |_, _| unreachable!(), |_| Ok(0))
            .unwrap()
            .is_none()
    );
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 0);

    let dir = &temp.0;
    let guard = lock(dir).unwrap();
    for name in [
        "source-01.pcm",
        "source-02.pcm",
        "session.json",
        "events.jsonl",
        "keep.wav",
    ] {
        fs::write(dir.join(name), b"data").unwrap();
    }
    let held = File::options()
        .read(true)
        .share_mode(1)
        .open(raw(dir, 0))
        .unwrap();
    let error = discard_session(dir, guard, 3, true).unwrap_err();
    assert!(error.contains("source-01.pcm") && !error.contains("source-03.pcm"));
    assert!(dir.join("keep.wav").exists() && raw(dir, 0).exists());
    assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    drop(held);
}

#[test]
fn source_failure_stops_peers_retains_pcm() {
    let temp = Temp::new();
    let cfg = pair(&temp);
    let (live, rx) = Live::new(&cfg);
    let err = run(
        cfg,
        live,
        rx,
        |s, key| {
            if key == Source::Discord {
                return Err("activation failed".into());
            }
            fake(s, key)?;
            wait_for_stop(&s.status);
            Ok(())
        },
        |_| Ok(u64::MAX),
    )
    .unwrap_err();
    assert!(err.contains("activation failed"));
    let dir = pending(&temp.0).pop().unwrap();
    assert_eq!(fs::read(raw(&dir, 0)).unwrap(), signal(12000, 2));
    assert!(!dir.join("mix.mp3").exists());
}
#[test]
fn live_checkpoint_pause_marker_and_exclusive_recovery() {
    let temp = Temp::new();
    let mut cfg = options(&temp);
    cfg.mix_format = Format::Wav;
    let (live, rx) = Live::new(&cfg);
    let worker = live.clone();
    let job = thread::spawn(move || {
        run(
            cfg,
            worker,
            rx,
            |s, key| {
                fake(s, key)?;
                wait_for_stop(&s.status);
                Ok(())
            },
            |_| Ok(u64::MAX),
        )
    });
    let start = Instant::now();
    let dir = loop {
        if let Some(dir) = fs::read_dir(&temp.0)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| load_manifest(p).is_ok_and(|m| m.frames > 0))
        {
            break dir;
        }
        assert!(
            start.elapsed() < Duration::from_secs(6),
            "no checkpoint, frames={}, job finished={}",
            live.clock.frames(),
            job.is_finished()
        );
        thread::sleep(Duration::from_millis(100));
    };
    assert!(pending(&temp.0).is_empty());
    assert!(recover(&dir).unwrap_err().contains("already"));
    live.pause().unwrap();
    live.mark().unwrap();
    let frame = live.clock.frames();
    thread::sleep(Duration::from_millis(80));
    assert_eq!(live.clock.frames(), frame);
    live.pause().unwrap();
    live.stop.store(true, Relaxed);
    let file = job.join().unwrap().unwrap();
    assert!(file.exists());
    let events = fs::read_to_string(dir.join("events.jsonl")).unwrap();
    for name in ["marker", "pause", "resume"] {
        assert!(events.lines().any(|line| {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            event["event"] == name && event["frame"] == frame
        }));
    }
}

#[test]
fn automatic_markers_require_one_app_and_ignore_repeated_or_paused_observations() {
    let mut cfg = Settings::default();
    assert_eq!(cfg.media_action, MediaAction::Off);
    assert!(cfg.media_source().is_none());
    cfg.tracks.push(Track::new(Source::Firefox, "Browser"));
    assert!(cfg.media_source().is_none());
    cfg.tracks.remove(0);
    assert_eq!(cfg.media_source(), Some(&Source::Firefox));
    cfg.media_action = MediaAction::Mark;
    let (live, rx) = Live::new(&cfg);
    live.clock
        .start
        .set(Instant::now() - Duration::from_secs(1))
        .unwrap();
    live.observe_media("First").unwrap();
    live.observe_media("First").unwrap();
    assert!(rx.try_recv().is_err());
    live.pause().unwrap();
    live.observe_media("Skipped").unwrap();
    live.pause().unwrap();
    assert_eq!(rx.try_recv().unwrap().1, "pause");
    assert_eq!(rx.try_recv().unwrap().1, "resume");
    live.observe_media("Second").unwrap();
    let (frame, kind, title) = rx.try_recv().unwrap();
    assert!(title.is_none());
    assert!(frame >= RATE);
    assert_eq!(kind, "media_marker");
    live.mark().unwrap();
    assert_eq!(rx.try_recv().unwrap().1, "marker");
    live.stop.store(true, Relaxed);
    live.observe_media("Third").unwrap();
    assert!(rx.try_recv().is_err());
    assert_eq!(live.markers.load(Relaxed), 2);
}

#[test]
fn split_wav_preserves_every_frame_and_ignores_manual_or_invalid_cuts() {
    let temp = Temp::new();
    let dir = &temp.0;
    let mut cfg = options(&temp);
    cfg.tracks = vec![Track::new(Source::Firefox, "Browser")];
    cfg.media_action = MediaAction::Split;
    cfg.track_format = Format::Wav;
    cfg.mix_format = Format::Wav;
    let pcm = signal(24001, 2);
    fs::write(raw(dir, 0), &pcm).unwrap();
    let mut log = File::create_new(dir.join("events.jsonl")).unwrap();
    for frame in [0, 17001, 12001, 12001, 24001, 90000] {
        writeln!(
            log,
            "{}",
            serde_json::json!({"event":"media_marker","frame":frame})
        )
        .unwrap();
    }
    writeln!(log, "{}", serde_json::json!({"event":"marker","frame":300})).unwrap();
    write!(log, "{{").unwrap();
    drop(log);
    let mut m = Manifest {
        spans: Vec::new(),
        options: cfg,
        frames: 24001,
        complete: false,
        published: None,
    };
    assert_eq!(
        boundaries(dir, &m).unwrap().into_keys().collect::<Vec<_>>(),
        [0, 12001, 17001, 24001]
    );
    m.options.media_action = MediaAction::Mark;
    assert_eq!(
        boundaries(dir, &m).unwrap().into_keys().collect::<Vec<_>>(),
        [0, 24001]
    );
    m.options.media_action = MediaAction::Split;
    m.options
        .tracks
        .push(Track::new(Source::Discord, "Discord"));
    assert_eq!(
        boundaries(dir, &m).unwrap().into_keys().collect::<Vec<_>>(),
        [0, 24001]
    );
    m.options.tracks.pop();
    assert_eq!(finish(dir, &mut m, None).unwrap().path, *dir);
    assert!(!dir.join("mix.wav").exists());
    assert_eq!(&fs::read(dir.join("01-Browser.wav")).unwrap()[44..], pcm);
    let mut joined = vec![];
    for (index, frames) in [12001, 5000, 7000].into_iter().enumerate() {
        let part = dir.join(format!("mix-{:03}.wav", index + 1));
        assert_eq!(decode(&part, 2).len(), frames);
        joined.extend_from_slice(&fs::read(part).unwrap()[44..]);
    }
    assert_eq!(joined, pcm);
}

#[test]
fn split_recovery_keeps_audio_when_journal_ends_mid_utf8() {
    let temp = Temp::new();
    let dir = &temp.0;
    let mut cfg = options(&temp);
    cfg.tracks = vec![Track::new(Source::Firefox, "Browser")];
    cfg.keep = false;
    cfg.media_action = MediaAction::Split;
    cfg.mix_format = Format::Wav;
    let pcm = signal(9600, 2);
    fs::write(raw(dir, 0), &pcm).unwrap();
    let mut journal = b"{\"event\":\"media_marker\",\"frame\":4800}\n{\"title\":\"".to_vec();
    journal.extend_from_slice(&"音".as_bytes()[..2]);
    fs::write(dir.join("events.jsonl"), journal).unwrap();
    atomic_json(
        &dir.join("session.json"),
        &Manifest {
            spans: vec![],
            options: cfg,
            frames: 9600,
            complete: false,
            published: None,
        },
    )
    .unwrap();
    let dest = recover(dir).unwrap();
    let first = fs::read(dest.join("mix-001.wav")).unwrap();
    let second = fs::read(dest.join("mix-002.wav")).unwrap();
    assert_eq!([&first[44..], &second[44..]].concat(), pcm);
}

#[test]
fn recover_split_mp3_and_decode_both_parts() {
    let temp = Temp::new();
    let dir = &temp.0;
    let mut cfg = options(&temp);
    cfg.tracks = vec![Track::new(Source::Firefox, "Browser")];
    cfg.keep = false;
    cfg.media_action = MediaAction::Split;
    let pcm = signal(48001, 2);
    fs::write(raw(dir, 0), &pcm).unwrap();
    fs::write(
        dir.join("events.jsonl"),
        r#"{"event":"media_marker","frame":18001}"#,
    )
    .unwrap();
    atomic_json(
        &dir.join("session.json"),
        &Manifest {
            spans: Vec::new(),
            options: cfg,
            frames: 0,
            complete: false,
            published: None,
        },
    )
    .unwrap();
    let dest = recover(dir).unwrap();
    assert_ne!(dest, *dir);
    assert_eq!(fs::read(raw(dir, 0)).unwrap(), pcm);
    for (index, frames) in [18001, 30000].into_iter().enumerate() {
        let audio = decode(&dest.join(format!("mix-{:03}.mp3", index + 1)), 2);
        assert!(audio.len().abs_diff(frames) < 3456);
        assert!(audio.iter().any(|v| v.abs() > 0.2));
    }
}

#[test]
fn split_titles_follow_the_new_segment_and_survive_recovery() {
    let temp = Temp::new();
    let dir = &temp.0;
    let mut cfg = options(&temp);
    cfg.tracks = vec![Track::new(Source::Firefox, "Browser")];
    cfg.media_action = MediaAction::Split;
    cfg.keep = false;
    cfg.mix_format = Format::Wav;
    let (live, rx) = Live::new(&cfg);
    live.observe_media("Opening: Part / One?\0Guest").unwrap();
    assert_eq!(live.markers.load(Relaxed), 0);
    live.clock
        .start
        .set(Instant::now() - Duration::from_millis(100))
        .unwrap();
    live.observe_media("Closing...\0Guest").unwrap();
    live.observe_media("Closing...\0Guest").unwrap();
    let mut log = File::create_new(dir.join("events.jsonl")).unwrap();
    let events: Vec<_> = rx.try_iter().collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, 0);
    for (frame, event, title) in events {
        writeln!(
            log,
            "{}",
            serde_json::json!({"frame":frame,"event":event,"title":title})
        )
        .unwrap();
    }
    drop(log);
    fs::write(raw(dir, 0), signal(24000, 2)).unwrap();
    atomic_json(
        &dir.join("session.json"),
        &Manifest {
            spans: Vec::new(),
            options: cfg,
            frames: 0,
            complete: false,
            published: None,
        },
    )
    .unwrap();
    let dest = recover(dir).unwrap();
    let first = decode(&dest.join("001 - Opening Part One.wav"), 2);
    let second = decode(&dest.join("002 - Closing.wav"), 2);
    assert_eq!(first.len() + second.len(), 24000);
    assert_eq!(safe_title("..\\../:*?"), "");
    assert_eq!(safe_title("  Café 東京  "), "Café 東京");
}

#[test]
fn split_with_one_title_names_the_only_mix() {
    let temp = Temp::new();
    let mut cfg = options(&temp);
    cfg.tracks = vec![Track::new(Source::Firefox, "Browser")];
    cfg.media_action = MediaAction::Split;
    cfg.keep = false;
    cfg.mix_format = Format::Wav;
    let (live, rx) = Live::new(&cfg);
    live.observe_media("인터뷰 東京 – Café\0Guest").unwrap();
    let path = run(cfg, live, rx, fake, |_| Ok(u64::MAX)).unwrap();
    assert_eq!(path.file_name().unwrap(), "001 - 인터뷰 東京 – Café.wav");
    assert!(!decode(&path, 2).is_empty());
}

#[test]
fn changing_sources_preserves_audio_timing_and_mix_gain() {
    let temp = Temp::new();
    let mut cfg = options(&temp);
    cfg.mix_format = Format::Wav;
    cfg.track_format = Format::Wav;
    let mic = cfg.tracks[0].clone();
    let discord = Track::new(Source::Discord, "Discord");
    let (live, events) = Live::new(&cfg);
    let worker = live.clone();
    let job = thread::spawn(move || {
        run(
            cfg,
            worker,
            events,
            |s, source| {
                s.started(2);
                let sample = if source == Source::Discord {
                    6000i16
                } else {
                    2000i16
                };
                let packet = sample.to_le_bytes().repeat(2 * 24000);
                s.status.connections.fetch_add(1, Relaxed);
                // The backend reports wall time, including paused ticks.
                let skipped = s
                    .status
                    .clock
                    .as_ref()
                    .unwrap()
                    .state
                    .lock()
                    .unwrap()
                    .skipped;
                let stamp = (s.status.added * 10_000_000).div_ceil(RATE) + skipped;
                s.packet(Some(stamp), false, &packet);
                wait_for_stop(&s.status);
                Ok(())
            },
            |_| Ok(u64::MAX),
        )
    });
    let wait = |s: &Status| wait_frames(s, s.added + 24000);
    let first = live.statuses()[0].clone();
    wait(&first);
    live.add(&discord).unwrap();
    assert!(live.add(&discord).is_err());
    let second = live.statuses()[1].clone();
    wait(&second);
    live.pause().unwrap();
    live.remove(&mic.source).unwrap();
    assert!(live.clock.paused());
    let cut = *first.removed.get().unwrap();
    live.pause().unwrap();
    thread::sleep(Duration::from_millis(30));
    live.remove(&discord.source).unwrap();
    assert!(live.statuses().is_empty());
    thread::sleep(Duration::from_millis(30));
    live.add(&mic).unwrap();
    let last = live.statuses()[0].clone();
    wait(&last);
    live.stop.store(true, Relaxed);
    assert!(live.add(&discord).is_err());
    let path = job.join().unwrap().unwrap();
    let m = load_manifest(path.parent().unwrap()).unwrap();
    assert_eq!(m.spans.len(), 3);
    let read = |name: &str| {
        let bytes = fs::read(path.with_file_name(name)).unwrap();
        bytes[44..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect::<Vec<_>>()
    };
    let mix = read("mix.wav");
    let end = *second.removed.get().unwrap() as usize;
    let start = second.added as usize;
    let cut = cut as usize;
    let again = last.added as usize;
    assert_eq!(mix[start - 1], 2000);
    assert_eq!(mix[start], 4000);
    assert_eq!(mix[cut - 1], 4000);
    assert_eq!(mix[cut], 6000);
    assert!(mix[end..again].iter().all(|v| *v == 0));
    assert_eq!(mix[again], 2000);
    let first_track = read("01-Default microphone.wav");
    assert_eq!(first_track.len(), mix.len());
    assert!(first_track[cut..].iter().all(|v| *v == 0));
    assert!(
        read("03-Default microphone.wav")[..again]
            .iter()
            .all(|v| *v == 0)
    );
}

#[test]
fn recovery_uses_join_and_leave_frames_for_repeated_sources() {
    let temp = Temp::new();
    let mut cfg = options(&temp);
    cfg.tracks.push(cfg.tracks[0].clone());
    cfg.mix_format = Format::Wav;
    cfg.track_format = Format::Wav;
    let dir = session::reserve(&temp.0).unwrap();
    let manifest = Manifest {
        options: cfg,
        frames: 8,
        complete: false,
        published: None,
        spans: vec![
            Span {
                start: 0,
                end: Some(2),
            },
            Span {
                start: 5,
                end: None,
            },
        ],
    };
    atomic_json(&dir.join("session.json"), &manifest).unwrap();
    fs::write(raw(&dir, 0), 1000i16.to_le_bytes().repeat(8)).unwrap();
    fs::write(raw(&dir, 1), 2000i16.to_le_bytes().repeat(6)).unwrap();
    let mix = recover(&dir).unwrap();
    let bytes = fs::read(&mix).unwrap();
    let samples: Vec<_> = bytes[44..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|v| i16::from_le_bytes([v[0], v[1]]))
        .collect();
    assert_eq!(samples, [1000, 1000, 0, 0, 0, 2000, 2000, 2000]);
    assert_eq!(fs::metadata(raw(&dir, 0)).unwrap().len(), 16);
}

#[test]
fn changed_membership_rebases_media_without_relabeling_the_start() {
    for initially_mixed in [false, true] {
        let mut cfg = Settings::default();
        let mic = cfg.tracks.remove(0);
        cfg.tracks.push(Track::new(Source::Firefox, "Browser"));
        cfg.media_action = MediaAction::Split;
        if initially_mixed {
            cfg.tracks.push(mic.clone());
        }
        let (live, rx) = Live::new(&cfg);
        if !initially_mixed {
            live.observe_media("Opening").unwrap();
            assert_eq!(rx.try_recv().unwrap().1, "media_start");
            live.add(&mic).unwrap();
        }
        live.remove(&mic.source).unwrap();
        live.observe_media("New baseline").unwrap();
        assert!(rx.try_recv().is_err());
        live.observe_media("Next").unwrap();
        let (_, event, title) = rx.try_recv().unwrap();
        assert_eq!(event, "media_marker");
        assert_eq!(title.as_deref(), Some("Next"));
    }
}

#[test]
fn full_event_queue_does_not_toggle_pause_without_logging_it() {
    let (live, _rx) = Live::new(&Settings::default());
    for _ in 0..256 {
        live.mark().unwrap();
    }
    assert!(live.pause().is_err());
    assert!(!live.clock.paused());
}

#[test]
fn failed_export_cleans_only_its_own_scratch_files() {
    let temp = Temp::new();
    let dir = &temp.0;
    let mut cfg = options(&temp);
    cfg.track_format = Format::Wav;
    let mut m = Manifest {
        options: cfg,
        frames: 24000,
        complete: false,
        published: None,
        spans: vec![],
    };
    let data = signal(12000, 2);
    fs::write(raw(dir, 0), &data).unwrap();
    let existing = dir.join("01-Default microphone.wav");
    fs::write(&existing, b"existing").unwrap();
    assert!(finish(dir, &mut m, None).is_err());
    assert!(!dir.join("mix.pcm").exists());
    assert!(!dir.join("aligned.pcm").exists());
    assert_eq!(fs::read(existing).unwrap(), b"existing");
    assert_eq!(fs::read(raw(dir, 0)).unwrap(), data);
    assert!(!load_manifest(dir).unwrap().complete);
    fs::write(dir.join("mix.pcm"), b"foreign").unwrap();
    assert!(finish(dir, &mut m, None).is_err());
    assert_eq!(fs::read(dir.join("mix.pcm")).unwrap(), b"foreign");
}

#[test]
fn recovery_scan_names_missing_tracks_and_keeps_prior_folder_retries() {
    let temp = Temp::new();
    let dir = session::reserve(&temp.0).unwrap();
    let m = Manifest {
        spans: vec![],
        options: pair(&temp),
        frames: 12000,
        complete: false,
        published: None,
    };
    atomic_json(&dir.join("session.json"), &m).unwrap();
    let data = signal(12000, 2);
    fs::write(raw(&dir, 0), &data).unwrap();
    let list = scan_recovery(&temp.0, vec![dir.clone()]);
    assert!(list.blocked.is_empty());
    assert_eq!(list.ready.len(), 1);
    assert_eq!(list.ready[0].missing[&1], "Discord");
    assert!(recover(&dir).unwrap_err().contains("source-02.pcm"));
    assert_eq!(fs::read(raw(&dir, 0)).unwrap(), data);
    fs::write(raw(&dir, 1), []).unwrap();
    let other = temp.0.join("new-folder");
    let full = Recovery {
        dir: dir.clone(),
        missing: MissingTracks::new(),
    };
    assert_eq!(
        scan_recovery(&other, vec![dir.clone()]).ready,
        vec![full.clone()]
    );
    assert_eq!(scan_recovery(&temp.0, vec![dir]).ready, vec![full]);
}

#[test]
fn partial_recovery_keeps_timing_levels_and_silent_stems() {
    for timed in [false, true] {
        let temp = Temp::new();
        let dir = session::reserve(&temp.0).unwrap();
        let mut cfg = pair(&temp);
        cfg.mix_format = Format::Wav;
        cfg.track_format = Format::Wav;
        let spans = if timed {
            vec![
                Span {
                    start: 0,
                    end: None,
                },
                Span {
                    start: 2,
                    end: Some(5),
                },
            ]
        } else {
            vec![]
        };
        let m = Manifest {
            options: cfg,
            spans,
            frames: 8,
            complete: false,
            published: None,
        };
        atomic_json(&dir.join("session.json"), &m).unwrap();
        assert!(scan_recovery(&temp.0, vec![]).ready.is_empty());
        let data = 1000i16.to_le_bytes().repeat(12);
        fs::write(raw(&dir, 0), &data).unwrap();
        let plan = scan_recovery(&temp.0, vec![]).ready.pop().unwrap();
        let path = prepare_recovery(plan).unwrap().export().unwrap().path;
        let samples = |file: PathBuf| {
            fs::read(file).unwrap()[44..]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>()
        };
        assert_eq!(samples(path.with_file_name("02-Discord.wav")), vec![0; 8]);
        assert_eq!(
            samples(path.with_file_name("01-Default microphone.wav")),
            [1000, 1000, 1000, 1000, 1000, 1000, 0, 0]
        );
        assert_eq!(
            samples(path),
            if timed {
                [1000, 1000, 500, 500, 500, 1000, 0, 0]
            } else {
                [500, 500, 500, 500, 500, 500, 0, 0]
            }
        );
        assert_eq!(fs::read(raw(&dir, 0)).unwrap(), data);
        assert!(!raw(&dir, 1).exists());
        assert!(load_manifest(&dir).unwrap().complete);
    }
}

#[test]
fn partial_recovery_rechecks_approved_files_at_export() {
    let temp = Temp::new();
    let dir = session::reserve(&temp.0).unwrap();
    let mut cfg = pair(&temp);
    cfg.keep = false;
    cfg.mix_format = Format::Wav;
    let m = Manifest {
        options: cfg,
        spans: vec![],
        frames: 8,
        complete: false,
        published: None,
    };
    atomic_json(&dir.join("session.json"), &m).unwrap();
    fs::write(raw(&dir, 0), 1000i16.to_le_bytes().repeat(16)).unwrap();
    let plan = scan_recovery(&temp.0, vec![]).ready.pop().unwrap();
    let job = prepare_recovery(plan.clone()).unwrap();
    fs::remove_file(raw(&dir, 0)).unwrap();
    fs::write(raw(&dir, 1), 2000i16.to_le_bytes().repeat(16)).unwrap();
    assert!(job.export().unwrap_err().contains("source-01.pcm"));
    assert!(!load_manifest(&dir).unwrap().complete);
    fs::write(raw(&dir, 0), 1000i16.to_le_bytes().repeat(16)).unwrap();
    let path = prepare_recovery(plan).unwrap().export().unwrap().path;
    assert_eq!(
        &fs::read(path).unwrap()[44..],
        1500i16.to_le_bytes().repeat(16)
    );
}

thread_local! {
    pub(super) static EXIT_AFTER_TRACK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn interrupted_background_export_recovers_all_tracks_and_markers() {
    const ROOT: &str = "DUMMY_REC_TEST_EXPORT_ROOT";
    if let Some(root) = std::env::var_os(ROOT) {
        let mut cfg = Settings {
            folder: root.into(),
            mix_format: Format::Wav,
            track_format: Format::Wav,
            ..Default::default()
        };
        cfg.tracks.push(Track::new(Source::Discord, "Discord"));
        let (live, events) = Live::new(&cfg);
        live.clock.fixed_ticks.set(10_000_000).unwrap();
        live.mark().unwrap();
        let recording = capture(cfg, live, events, fake, |_| Ok(u64::MAX))
            .unwrap()
            .unwrap();
        thread::spawn(move || {
            EXIT_AFTER_TRACK.set(true);
            recording.export().unwrap();
        })
        .join()
        .unwrap();
        panic!("export unexpectedly completed");
    }

    let temp = Temp::new();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "project::tests::interrupted_background_export_recovers_all_tracks_and_markers",
        ])
        .env(ROOT, &temp.0)
        .spawn()
        .unwrap();
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert_eq!(status.code(), Some(73));
            break;
        }
        if start.elapsed() > Duration::from_secs(20) {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "background export did not exit after first track, files: {:?}",
                fs::read_dir(&temp.0).unwrap().collect::<Vec<_>>()
            );
        }
        thread::sleep(Duration::from_millis(10));
    }
    let dirs = pending(&temp.0);
    assert_eq!(dirs.len(), 1);
    let dir = &dirs[0];
    let first = dir.join("01-Default microphone.wav");
    let journal = dir.join("events.jsonl");
    let originals = [
        first.clone(),
        journal.clone(),
        raw(dir, 0),
        raw(dir, 1),
        dir.join("mix.pcm"),
    ]
    .map(|path| {
        let data = fs::read(&path).unwrap();
        (path, data)
    });
    assert!(fs::read_to_string(journal).unwrap().lines().any(|line| {
        let entry: serde_json::Value = serde_json::from_str(line).unwrap();
        entry["event"] == "marker" && entry["frame"] == 48000
    }));
    assert!(!dir.join("mix.wav").exists());
    let mix = recover(dir).unwrap();
    assert_ne!(mix.parent().unwrap(), dir);
    let mic = decode(&first, 2);
    assert_eq!(
        mic,
        decode(&mix.with_file_name("01-Default microphone.wav"), 2)
    );
    let discord = decode(&mix.with_file_name("02-Discord.wav"), 2);
    let combined = decode(&mix, 2);
    assert_eq!(
        (mic.len(), discord.len(), combined.len()),
        (48000, 48000, 48000)
    );
    assert_eq!(mic[..12000], discord[36000..]);
    assert!(mic[..12000].iter().any(|v| v.abs() > 0.3));
    assert!(
        mic[12000..]
            .iter()
            .chain(&discord[..36000])
            .all(|&v| v == 0.)
    );
    for i in 0..48000 {
        assert!((combined[i] - (mic[i] + discord[i]) * 0.5).abs() < 0.00004);
    }
    for (path, data) in originals {
        assert!(
            fs::read(&path).unwrap() == data,
            "modified {}",
            path.display()
        );
    }
    assert!(pending(&temp.0).is_empty());
    assert!(recover(dir).is_err());
}
