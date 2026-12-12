use crate::discord::{self, Process};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use windows_sys::Win32::{
    Foundation::{FILETIME, INVALID_HANDLE_VALUE, WAIT_TIMEOUT},
    System::{Diagnostics::ToolHelp::*, RemoteDesktop::ProcessIdToSessionId, Threading::*},
};

pub struct Target {
    pub path: String,
    pub process: Process,
    handle: OwnedHandle,
}

impl Target {
    pub fn alive(&self) -> bool {
        // SAFETY: the handle is owned for the duration of this nonblocking query.
        unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
}

fn session(pid: u32) -> io::Result<u32> {
    let mut id = 0;
    // SAFETY: id points to a writable DWORD.
    if unsafe { ProcessIdToSessionId(pid, &mut id) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(id)
}

fn wide(buf: &[u16]) -> String {
    String::from_utf16_lossy(buf.split(|&x| x == 0).next().unwrap_or_default())
}

pub(super) fn session_path(pid: u32) -> Option<String> {
    Some(inspect(pid, 0, session(std::process::id()).ok()?)?.path)
}

fn inspect(pid: u32, parent: u32, current: u32) -> Option<Target> {
    if pid == std::process::id() || pid == 0 {
        return None;
    }
    // SAFETY: acquire a query-only process handle and keep it through activation.
    // All output buffers below are initialized, writable and sized in UTF-16 units.
    unsafe {
        let raw = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        );
        if raw.is_null() {
            return None;
        }
        let handle = OwnedHandle::from_raw_handle(raw);
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        if QueryFullProcessImageNameW(raw, 0, path.as_mut_ptr(), &mut len) == 0 {
            return None;
        }
        let path = wide(&path[..len as usize]);
        if session(pid).ok()? != current {
            return None;
        }
        let [mut start, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
        if GetProcessTimes(raw, &mut start, &mut exit, &mut kernel, &mut user) == 0 {
            return None;
        }
        let created = (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime);
        let target = Target {
            path,
            handle,
            process: Process {
                pid,
                parent,
                created,
            },
        };
        target.alive().then_some(target)
    }
}

pub fn list(filter: Option<&crate::project::Source>) -> Result<Vec<Target>, String> {
    let current = session(std::process::id()).map_err(|e| e.to_string())?;
    let mut targets = Vec::new();
    // SAFETY: ToolHelp snapshot ownership transfers once, and dwSize describes entry.
    unsafe {
        let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error().to_string());
        }
        let snapshot = OwnedHandle::from_raw_handle(raw);
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snapshot.as_raw_handle(), &mut entry) == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        loop {
            let name = wide(&entry.szExeFile);
            if filter.is_none_or(|key| matches_name(key, &name, current))
                && let Some(t) = inspect(entry.th32ProcessID, entry.th32ParentProcessID, current)
                && filter.is_none_or(|key| matches_path(key, &t.path, current))
            {
                targets.push(t);
            }
            if Process32NextW(snapshot.as_raw_handle(), &mut entry) == 0 {
                break;
            }
        }
    }
    Ok(targets)
}

fn matches_name(key: &crate::project::Source, name: &str, current: u32) -> bool {
    use crate::project::Source;
    match key {
        Source::Discord => discord::matches(name, current, current),
        Source::Chrome | Source::Firefox | Source::Spotify => {
            Source::featured(name).as_ref() == Some(key)
        }
        Source::App(path) => path
            .rsplit('\\')
            .next()
            .is_some_and(|x| x.eq_ignore_ascii_case(name)),
        _ => false,
    }
}
pub fn matches_path(key: &crate::project::Source, path: &str, current: u32) -> bool {
    match key {
        crate::project::Source::App(expected) => expected.eq_ignore_ascii_case(path),
        _ => matches_name(key, path.rsplit('\\').next().unwrap_or_default(), current),
    }
}
pub fn discover(key: &crate::project::Source) -> Result<Option<Target>, String> {
    let targets = list(Some(key))?;
    let processes: Vec<_> = targets.iter().map(|t| t.process).collect();
    let selected = discord::root(&processes);
    Ok(targets.into_iter().find(|t| Some(t.process) == selected))
}

#[test]
fn selected_process_identity_and_tree_root() {
    use crate::discord::Process;
    use crate::project::Source;
    let key = Source::App(r"C:\Apps\Voice.exe".into());
    assert!(matches_path(&key, r"c:\apps\VOICE.exe", 3));
    assert!(!matches_path(&key, r"D:\Other\Voice.exe", 3));
    assert!(!matches_path(&Source::Input(None), r"C:\Apps\Voice.exe", 3));
    assert!(discord::matches("DISCORD.exe", 3, 3));
    assert!(!discord::matches("Discord.exe", 2, 3));
    assert!(!discord::matches("FakeDiscord.exe", 3, 3));
    let parent = Process {
        pid: 17,
        parent: 5,
        created: 1,
    };
    let child = Process {
        pid: 18,
        parent: 17,
        created: 2,
    };
    let replacement = Process {
        pid: 5,
        parent: 0,
        created: 3,
    };
    assert_eq!(discord::root(&[child, replacement, parent]), Some(parent));
    assert_eq!(discord::root(&[]), None);
}
