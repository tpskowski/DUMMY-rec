use crate::Source;
use ::windows::{
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::Result,
};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

#[derive(Clone, PartialEq)]
struct Item {
    identity: String,
    app: String,
    playing: bool,
    text: String,
}

fn read(session: Session) -> Result<Option<Item>> {
    let playing = match session.GetPlaybackInfo()?.PlaybackStatus()? {
        Status::Playing => true,
        Status::Paused => false,
        _ => return Ok(None),
    };
    let app = session.SourceAppUserModelId()?.to_string();
    let props = session.TryGetMediaPropertiesAsync()?.join()?;
    let title = props.Title()?.to_string();
    let artist = props.Artist().unwrap_or_default().to_string();
    Ok(item(app, playing, &title, &artist))
}

fn item(app: String, playing: bool, title: &str, artist: &str) -> Option<Item> {
    let clean = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(256)
            .collect::<String>()
    };
    let title = clean(title);
    let artist = clean(artist);
    if title.is_empty() {
        return None;
    }
    let mut text = if playing {
        title.clone()
    } else {
        format!("Paused · {title}")
    };
    if !artist.is_empty() && artist != title {
        text.push_str(" — ");
        text.push_str(&artist);
    }
    Some(Item {
        app,
        playing,
        text,
        identity: format!("{title}\0{artist}"),
    })
}

fn matches_app(id: &str, source: &Source) -> bool {
    let name = match source {
        Source::App(path) => path.rsplit('\\').next().unwrap_or(path),
        Source::Spotify => "spotify.exe",
        Source::Firefox => "firefox.exe",
        Source::Chrome => "chrome.exe",
        Source::Discord => "discord.exe",
        _ => return false,
    };
    if let Source::App(path) = source
        && id.contains('\\')
    {
        return path.eq_ignore_ascii_case(id);
    }
    let id = id.rsplit('\\').next().unwrap_or(id);
    if name.eq_ignore_ascii_case(id)
        || name
            .strip_suffix(".exe")
            .is_some_and(|stem| stem.eq_ignore_ascii_case(id))
    {
        return true;
    }
    match id.to_ascii_lowercase().as_str() {
        "spotifyab.spotifymusic_zpdnekdrzrea0!spotify" => name.eq_ignore_ascii_case("spotify.exe"),
        "google chrome" => name.eq_ignore_ascii_case("chrome.exe"),
        "mozilla firefox" | "308046b0af4a39cb" | "e7cf176e110c211b" => {
            name.eq_ignore_ascii_case("firefox.exe")
        }
        "msedge" | "microsoft edge" => name.eq_ignore_ascii_case("msedge.exe"),
        _ => false,
    }
}

fn selected_item<'a>(items: &'a [Item], source: &Source) -> Option<&'a Item> {
    let mut matches = items.iter().filter(|item| matches_app(&item.app, source));
    let mut playing = matches.clone().filter(|item| item.playing);
    if let Some(item) = playing.next() {
        return playing.next().is_none().then_some(item);
    }
    let item = matches.next()?;
    matches.next().is_none().then_some(item)
}

fn select<'a>(items: &'a [Item], source: &Source) -> Option<&'a str> {
    selected_item(items, source).map(|item| item.text.as_str())
}

#[derive(Default)]
pub struct Media {
    latest: Option<Arc<Mutex<Vec<Item>>>>,
    items: Vec<Item>,
}

impl Media {
    #[cfg(test)]
    pub fn fixture() -> Self {
        Self {
            latest: None,
            items: vec![item("Spotify.exe".into(), true, "Example", "Guest").unwrap()],
        }
    }

    pub fn update(&mut self, ctx: &eframe::egui::Context) {
        if cfg!(test) {
            return;
        }
        let latest = self.latest.get_or_insert_with(|| {
            let data = Arc::new(Mutex::new(vec![]));
            let weak = Arc::downgrade(&data);
            let ctx = ctx.clone();
            let _ = thread::Builder::new()
                .name("Now Playing".into())
                .spawn(move || {
                    // SAFETY: initialize WinRT on this dedicated thread and release
                    // all session objects here before balancing initialization.
                    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                        return;
                    }
                    let mut manager = None;
                    while weak.strong_count() > 0 {
                        if manager.is_none() {
                            manager = Manager::RequestAsync().and_then(|op| op.join()).ok();
                        }
                        let mut items = vec![];
                        if let Some(sessions) = manager.as_ref().and_then(|m| m.GetSessions().ok())
                        {
                            for i in 0..sessions.Size().unwrap_or(0) {
                                if let Ok(Some(item)) = sessions.GetAt(i).and_then(read) {
                                    items.push(item);
                                }
                            }
                        } else {
                            manager = None;
                        }
                        if let Some(slot) = weak.upgrade() {
                            let mut current = slot.lock().unwrap();
                            if *current != items {
                                *current = items;
                                drop(current);
                                ctx.request_repaint();
                            }
                        }
                        thread::sleep(Duration::from_secs(1));
                    }
                    drop(manager);
                    unsafe { RoUninitialize() };
                });
            data
        });
        self.items.clone_from(&latest.lock().unwrap());
    }

    pub fn label(&self, source: &Source) -> Option<&str> {
        select(&self.items, source)
    }

    pub fn playing_identity(&self, source: &Source) -> Option<&str> {
        selected_item(&self.items, source)
            .filter(|item| item.playing)
            .map(|item| item.identity.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_store_and_desktop_players() {
        let spotify = Source::App(r"C:\Music\Spotify.exe".into());
        for id in [
            "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify",
            "Spotify.exe",
            "Spotify",
        ] {
            assert!(matches_app(id, &spotify));
            assert!(matches_app(id, &Source::Spotify));
            assert!(!matches_app(id, &Source::Output(None)));
        }
        assert!(!matches_app("SpotifyLauncher.exe", &spotify));
        assert!(!matches_app(r"D:\Other\Spotify.exe", &spotify));
        assert!(matches_app("firefox.exe", &Source::Firefox));
        assert!(matches_app("Chrome", &Source::Chrome));
    }

    #[test]
    fn prefer_one_playing_session_and_clear_ambiguous_or_empty_titles() {
        let mut items = vec![item("Firefox".into(), false, "First", "").unwrap()];
        assert_eq!(select(&items, &Source::Firefox), Some("Paused · First"));
        items.push(item("firefox.exe".into(), true, "Second\npart", "Guest").unwrap());
        assert_eq!(
            select(&items, &Source::Firefox),
            Some("Second part — Guest")
        );
        items.push(item("Firefox".into(), true, "Third", "").unwrap());
        assert_eq!(select(&items, &Source::Firefox), None);
        assert_eq!(select(&items, &Source::Chrome), None);
        assert!(item("Chrome".into(), true, "  ", "Guest").is_none());
    }

    fn desktop_sessions() -> Result<Vec<Item>> {
        // SAFETY: balance initialization on the test thread after dropping sessions.
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        let result = (|| -> Result<Vec<Item>> {
            let sessions = Manager::RequestAsync()?.join()?.GetSessions()?;
            let mut items = Vec::new();
            for i in 0..sessions.Size()? {
                if let Some(entry) = read(sessions.GetAt(i)?)? {
                    items.push(entry);
                }
            }
            Ok(items)
        })();
        unsafe {
            RoUninitialize();
        }
        result
    }

    #[test]
    #[ignore = "requires a Windows desktop with access to media sessions"]
    fn windows_media_access() -> Result<()> {
        println!("{} titled sessions", desktop_sessions()?.len());
        Ok(())
    }

    #[test]
    #[ignore = "requires Spotify playing the track named in DUMMY_REC_TEST_TITLE"]
    fn windows_known_player() -> Result<()> {
        let expected = std::env::var("DUMMY_REC_TEST_TITLE")
            .expect("set DUMMY_REC_TEST_TITLE to the playing Spotify title");
        let items = desktop_sessions()?;
        let playing =
            selected_item(&items, &Source::Spotify).expect("expected one playing Spotify session");
        assert!(playing.playing);
        assert_eq!(playing.identity.split('\0').next(), Some(expected.as_str()));
        Ok(())
    }
}
