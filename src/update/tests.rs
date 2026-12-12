use super::*;
use crate::{
    project::{Settings, Source, Track},
    session::tests::Temp,
};
use std::fs;

pub(super) fn release(tag: &str) -> Release {
    let asset = |id: u64, name: &str| {
        serde_json::json!({
            "name":name,"state":"uploaded","size":100,"id":id,
            "browser_download_url":format!("{REPO}/releases/download/{tag}/{name}")
        })
    };
    let json = serde_json::json!({
        "id":73,"tag_name":tag,"html_url":format!("{REPO}/releases/tag/{tag}"),
        "draft":false,"prerelease":false,"body":"Local release notes",
        "assets":[asset(11,EXE),asset(12,SUM)]
    });
    decode(&serde_json::to_vec(&json).unwrap()).unwrap()
}

#[test]
fn stable_versions_use_semantic_order_and_exact_skips() {
    for (tag, yes) in [
        ("v1.0.0", true),
        ("v0.10.0", true),
        ("v0.9.1", true),
        ("v0.9.0", false),
        ("v0.8.99", false),
        ("v1.0.0-rc.1", false),
    ] {
        assert_eq!(release(tag).available("0.9.0", None).unwrap(), yes);
    }
    let mut r = release("v1.0.0");
    assert!(!r.available("0.9.0", Some("v1.0.0")).unwrap());
    assert!(r.available("0.9.0", Some("v0.10.0")).unwrap());
    r.draft = true;
    assert!(!r.available("0.9.0", None).unwrap());
    r.draft = false;
    r.prerelease = true;
    assert!(!r.available("0.9.0", None).unwrap());
    for bad in ["1.0.0", "v01.2.3", "v1.2", "v1.2.3/../", "v1.0.0+other"] {
        assert!(release(bad).available("0.9.0", None).is_err());
    }
}

#[test]
fn github_failures_and_redirects_are_bounded() {
    assert!(!http::status(404).unwrap());
    for code in [401, 403, 429, 500, 502, 302] {
        assert!(http::status(code).is_err());
    }
    assert!(decode(b"oops").is_err());
    assert!(decode(b"{}").is_err());
    assert!(http::destination(API, false).is_ok());
    assert!(
        http::destination(
            "https://release-assets.githubusercontent.com/object?sig=example",
            true
        )
        .is_ok()
    );
    for bad in [
        "http://release-assets.githubusercontent.com/x",
        "https://github.com.attacker.invalid/x",
        "https://objects.githubusercontent.com@evil.test/x",
        "https://release-assets.githubusercontent.com:443/x",
        "https://localhost/x",
    ] {
        assert!(http::destination(bad, true).is_err());
    }
}

#[test]
fn daily_limit_persists_success_and_failure_manual_check_can_retry() {
    let t = Temp::new();
    let check_at = |time| check(&t.0, false, None, time, || panic!("network called twice"));
    assert!(check(&t.0, false, None, 10, || Err("offline".into())).is_err());
    assert!(check_at(10 + DAY - 1).unwrap().is_none());
    assert!(
        check(&t.0, false, None, 10 + DAY, || Ok(Some(release("v99.0.0"))))
            .unwrap()
            .is_some()
    );
    assert!(check_at(10 + DAY + 1).unwrap().is_some());
    assert!(
        check(&t.0, false, Some("v99.0.0"), 20 + DAY, || panic!())
            .unwrap()
            .is_none()
    );
    assert!(
        check(&t.0, true, None, 20 + DAY, || Ok(None))
            .unwrap()
            .is_none()
    );
    assert!(check_at(21 + DAY).unwrap().is_none());
}

#[test]
fn wrong_repository_tag_duplicate_or_missing_asset_rejected() {
    for i in 0..8 {
        let mut r = release("v1.0.0");
        match i {
            0 => r.html_url = "https://github.com/other/DUMMY-rec/releases/tag/v1.0.0".into(),
            1 => {
                r.assets[0].browser_download_url = format!("{REPO}/releases/download/v0.9.0/{EXE}")
            }
            2 => r.assets[0].name = "DUMMY-rec.exe.cmd".into(),
            3 => r.assets.push(r.assets[0].clone()),
            4 => {
                r.assets.pop();
            }
            5 => r.assets[0].size = MAX_EXE + 1,
            6 => r.assets[0].state = "new".into(),
            _ => r.assets[1].browser_download_url = "https://elsewhere.invalid/check".into(),
        }
        assert!(r.available("0.9.0", None).is_err());
    }
}

#[test]
fn mock_github_download_enforces_content_length_asset_and_checksum() {
    let data = b"abc";
    let hash = sha256(data).unwrap();
    assert_eq!(
        hash,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let sum = format!("{hash}  DUMMY-rec.exe\r\n");
    let mut r = release("v99.0.0");
    r.assets[0].size = data.len();
    r.assets[1].size = sum.len();
    let run = |selected: &Release, current: Option<Release>, body: &[u8]| {
        obtain(
            selected,
            &AtomicUsize::new(0),
            Package::Portable,
            current,
            |url, _, _| {
                Ok(Some(if url.ends_with(SUM) {
                    sum.as_bytes().to_vec()
                } else {
                    body.to_owned()
                }))
            },
        )
    };
    assert_eq!(run(&r, Some(r.clone()), data).unwrap().0, data);
    assert!(run(&r, None, data).is_err());
    for invalid in ["abcX", "ab", "def"] {
        assert!(run(&r, Some(r.clone()), invalid.as_bytes()).is_err());
    }
    let mut changed = r.clone();
    changed.id += 1;
    assert!(run(&r, Some(changed), data).is_err());
    let mut changed = r.clone();
    changed.assets[0].id += 1;
    assert!(run(&r, Some(changed), data).is_err());
    r.assets[0].digest = Some("sha256:bad".into());
    assert!(run(&r, Some(r.clone()), data).is_err());
    for bad in [
        format!("{hash}  other.exe"),
        format!("{sum}{sum}"),
        "0000  DUMMY-rec.exe".into(),
    ] {
        assert!(checksum(bad.as_bytes(), EXE).is_err());
    }
}

#[test]
fn legacy_preferences_survive_update_settings_roundtrip() {
    let mut old = Settings::default();
    old.tracks[0].gain = 73;
    old.favorites.push(Track::new(Source::Discord, "Discord"));
    let mut json = serde_json::to_value(old).unwrap();
    json.as_object_mut().unwrap().remove("auto_updates");
    let mut migrated: Settings = serde_json::from_value(json.clone()).unwrap();
    assert!(migrated.auto_updates && migrated.skipped_version.is_none());
    migrated.auto_updates = false;
    migrated.skipped_version = Some("v1.0.0".into());
    let temp = Temp::new();
    let path = temp.0.join("settings.json");
    migrated.save(&path).unwrap();
    let saved: Settings = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert!(!saved.auto_updates);
    assert_eq!(saved.skipped_version.as_deref(), Some("v1.0.0"));
    let mut after = serde_json::to_value(saved).unwrap();
    after.as_object_mut().unwrap().remove("auto_updates");
    after.as_object_mut().unwrap().remove("skipped_version");
    assert_eq!(json, after);
}

#[test]
fn installed_download_requires_matching_setup_pair_and_fresh_metadata() {
    let bytes = b"installer";
    let hash = sha256(bytes).unwrap();
    let sum = format!("{hash}  {SETUP}\r\n");
    let mut r = release("v99.0.0");
    let run = |shown: &Release, fresh: Release| {
        obtain(
            shown,
            &AtomicUsize::new(0),
            Package::Installer,
            Some(fresh),
            |url, _, _| {
                Ok(Some(if url.ends_with(SETUP_SUM) {
                    sum.as_bytes().to_vec()
                } else {
                    assert!(url.ends_with(SETUP));
                    bytes.to_vec()
                }))
            },
        )
    };
    assert!(run(&r, r.clone()).is_err());
    for (name, size) in [(SETUP, bytes.len()), (SETUP_SUM, sum.len())] {
        r.assets.push(Asset {
            id: r.assets.len() as u64 + 100,
            name: name.into(),
            browser_download_url: format!("{REPO}/releases/download/{}/{name}", r.tag_name),
            size,
            state: "uploaded".into(),
            digest: None,
        });
    }
    assert_eq!(run(&r, r.clone()).unwrap(), (bytes.to_vec(), hash));
    assert!(checksum(sum.as_bytes(), EXE).is_err());
    let mut changed = r.clone();
    changed.assets[2].id += 1;
    assert!(run(&r, changed).is_err());
    r.assets[2].digest = Some("sha256:bad".into());
    assert!(run(&r, r.clone()).is_err());
    r.assets.push(r.assets[3].clone());
    assert!(r.asset(SETUP_SUM, 1024).is_err());
}
