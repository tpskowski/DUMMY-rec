//! Portable updates use a temporary recorder copy. Managed installations
//! run the verified setup program with the existing install scope.
use super::{CURRENT, EXE, MAX_EXE, Package, Result, SETUP, parse_tag, sha256};
use std::{
    env,
    fs::{self, File},
    io::{Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::Command,
    ptr::null_mut,
    thread,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::*, Security::Cryptography::*, Storage::FileSystem::*, System::Threading::*,
    },
    core::w,
};

const PREFIX: &str = ".dummy-update-";
const HELPER: &str = "updater.exe";
const OLD: &str = "previous.exe";
const READ_ONLY: &str = "The app folder is not writable. Download DUMMY-rec.exe from GitHub and replace it manually after closing the app.";

fn io(e: std::io::Error) -> String {
    format!("Update file error: {e}")
}
fn local(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0)
}
fn stage_name(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn new_folder(root: &Path) -> Result<PathBuf> {
    let mut bytes = [0u8; 16];
    // SAFETY: the OS fills exactly the provided random buffer.
    if unsafe {
        BCryptGenRandom(
            null_mut(),
            bytes.as_mut_ptr(),
            16,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    } != 0
    {
        return Err("Cannot create a safe update folder.".into());
    }
    let dir = root.join(format!("{PREFIX}{:032x}", u128::from_le_bytes(bytes)));
    fs::create_dir(&dir).map_err(|_| READ_ONLY)?;
    Ok(dir)
}
fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = File::create_new(path).map_err(io)?;
    f.write_all(bytes).and_then(|_| f.sync_all()).map_err(io)
}

fn locked(path: &Path) -> Result<(File, Vec<u8>)> {
    if !local(path) {
        return Err("Missing or redirected update file.".into());
    }
    let mut f = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
        .map_err(io)?;
    let mut bytes = Vec::new();
    (&mut f)
        .take(MAX_EXE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() > MAX_EXE {
        return Err("Executable is too large.".into());
    }
    Ok((f, bytes))
}

fn version_info(path: &Path, version: &str, installer: bool) -> bool {
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the file is pinned read-only. The version buffer lives through
    // both queries. Compare only the exact expected UTF-16 string lengths.
    unsafe {
        let n = GetFileVersionInfoSizeW(path.as_ptr(), null_mut());
        if n == 0 || n > 1024 * 1024 {
            return false;
        }
        let mut buf = vec![0u32; (n as usize).div_ceil(4)];
        if GetFileVersionInfoW(path.as_ptr(), 0, n, buf.as_mut_ptr().cast()) == 0 {
            return false;
        }
        if installer {
            // Inno pads the string version. Check the numeric file version instead.
            let Ok(v) = semver::Version::parse(version) else {
                return false;
            };
            let mut ptr = null_mut();
            let mut len = 0;
            if VerQueryValueW(buf.as_ptr().cast(), w!("\\"), &mut ptr, &mut len) == 0
                || len < size_of::<VS_FIXEDFILEINFO>() as u32
                || ptr.is_null()
                || (ptr as usize) < buf.as_ptr() as usize
                || (ptr as usize).saturating_add(size_of::<VS_FIXEDFILEINFO>())
                    > buf.as_ptr() as usize + buf.len() * 4
            {
                return false;
            }
            let info = ptr.cast::<VS_FIXEDFILEINFO>().read_unaligned();
            return info.dwSignature == 0xfeef04bd
                && (info.dwFileVersionMS >> 16) as u64 == v.major
                && (info.dwFileVersionMS & 0xffff) as u64 == v.minor
                && (info.dwFileVersionLS >> 16) as u64 == v.patch
                && info.dwFileVersionLS & 0xffff == 0;
        }
        for (key, value) in [
            (w!("\\StringFileInfo\\040904b0\\ProductName"), "DUMMY:rec"),
            (w!("\\StringFileInfo\\040904b0\\ProductVersion"), version),
            (w!("\\StringFileInfo\\040904b0\\OriginalFilename"), EXE),
        ] {
            let mut ptr = null_mut();
            let mut len = 0;
            let expected: Vec<u16> = value.encode_utf16().chain([0]).collect();
            if VerQueryValueW(buf.as_ptr().cast(), key, &mut ptr, &mut len) == 0
                || len as usize != expected.len()
                || ptr.is_null()
                || !ptr.cast::<u16>().is_aligned()
                || (ptr as usize) < buf.as_ptr() as usize
                || (ptr as usize).saturating_add(expected.len() * 2)
                    > buf.as_ptr() as usize + buf.len() * 4
                || std::slice::from_raw_parts(ptr.cast::<u16>(), expected.len()) != expected
            {
                return false;
            }
        }
    }
    true
}

// Single trust boundary for both the staged and installed image. Future
// Authenticode publisher verification belongs here, while the file is locked.
pub(super) fn verify(path: &Path, hash: &str, version: &str) -> Result<File> {
    let (file, data) = locked(path)?;
    if sha256(&data)? != hash {
        return Err("SHA-256 mismatch. The download was discarded.".into());
    }
    let invalid = "Expected a Windows x64 DUMMY:rec executable matching the release.";
    let offset = data
        .get(60..64)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize)
        .ok_or(invalid)?;
    if !data.starts_with(b"MZ")
        || !data.get(offset..).is_some_and(|h| {
            h.starts_with(b"PE\0\0\x64\x86")
                && h.get(24..26) == Some(&[0x0b, 0x02])
                && h.get(23).is_some_and(|b| b & 0x20 == 0)
        })
        || !version_info(path, version, false)
    {
        return Err(invalid.into());
    }
    Ok(file)
}

struct Folder(PathBuf);
impl Drop for Folder {
    fn drop(&mut self) {
        cleanup(&self.0);
    }
}
fn cleanup(dir: &Path) {
    if !local(dir)
        || !dir
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(stage_name)
    {
        return;
    }
    for file in [EXE, OLD, HELPER, SETUP] {
        let _ = fs::remove_file(dir.join(file));
    }
    let _ = fs::remove_dir(dir);
}

pub(super) struct Staged {
    _candidate: File,
    _helper: File,
    folder: Folder,
    tag: String,
    hash: String,
}

pub(super) enum Prepared {
    Portable(Staged),
    Installer(Setup),
}

pub(super) struct Setup {
    _candidate: File,
    folder: Folder,
    command: Command,
}

fn setup_command(home: &Path, folder: &Path) -> Result<Command> {
    let scope = fs::read_to_string(home.join("DUMMY-rec.scope"))
        .map_err(|_| "Unknown installation scope. Run setup manually from GitHub.")?;
    let scope = match scope.trim() {
        "user" => "/CURRENTUSER",
        "machine" => "/ALLUSERS",
        _ => return Err("Invalid installation scope. Run setup manually from GitHub.".into()),
    };
    if !local(&home.join("DUMMY-rec.install")) || !local(&home.join(EXE)) {
        return Err("Cannot verify the installed copy.".into());
    }
    let mut command = Command::new(folder.join(SETUP));
    let mut dir = std::ffi::OsString::from("/DIR=");
    dir.push(home);
    command
        .current_dir(folder)
        .args(["/SILENT", "/NORESTART", "/SUPPRESSMSGBOXES", scope])
        .arg(dir)
        .arg(format!(
            "/DUMMYUPDATE={}",
            folder.file_name().unwrap().to_string_lossy()
        ));
    Ok(command)
}

impl Setup {
    pub(super) fn launch(mut self) -> Result<()> {
        let stage = self.folder.0.file_name().unwrap().to_str().unwrap();
        // Setup signals only after any UAC prompt and preflight checks. If the
        // user cancels, the old recorder stays open and drops the staged file.
        start_setup(stage, &mut self.command, 90_000)?;
        // The restarted recorder cleans the locked setup file after setup exits.
        std::mem::forget(self.folder);
        Ok(())
    }
}

pub(super) fn stage(data: &[u8], hash: &str, tag: &str, package: Package) -> Result<Prepared> {
    let target = env::current_exe().map_err(io)?;
    if package == Package::Portable {
        return stage_at(&target, data, hash, tag).map(Prepared::Portable);
    }
    let folder =
        Folder(new_folder(&env::temp_dir()).map_err(|_| "Cannot create temporary setup folder.")?);
    let command = setup_command(target.parent().unwrap(), &folder.0)?;
    let path = folder.0.join(SETUP);
    write_new(&path, data)?;
    let (file, bytes) = locked(&path)?;
    if sha256(&bytes)? != hash || !version_info(&path, &parse_tag(tag)?.to_string(), true) {
        return Err("Installer checksum or version mismatch. Download discarded.".into());
    }
    Ok(Prepared::Installer(Setup {
        _candidate: file,
        folder,
        command,
    }))
}

fn stage_at(target: &Path, data: &[u8], hash: &str, tag: &str) -> Result<Staged> {
    if !target
        .file_name()
        .is_some_and(|s| s.eq_ignore_ascii_case(EXE))
    {
        return Err("Use the original filename DUMMY-rec.exe to install updates.".into());
    }
    if !local(target) || target.metadata().map_err(io)?.permissions().readonly() {
        return Err(READ_ONLY.into());
    }
    let folder = Folder(new_folder(target.parent().unwrap())?);
    let candidate = folder.0.join(EXE);
    write_new(&candidate, data)?;
    let version = parse_tag(tag)?;
    let candidate = verify(&candidate, hash, &version.to_string())?;
    let helper = folder.0.join(HELPER);
    let (_old, original) = locked(target)?;
    write_new(&helper, &original)?;
    let helper = verify(&helper, &sha256(&original)?, CURRENT)?;
    Ok(Staged {
        _candidate: candidate,
        _helper: helper,
        folder,
        tag: tag.into(),
        hash: hash.into(),
    })
}

impl Staged {
    pub(super) fn launch(self) -> Result<()> {
        let _child = Command::new(self.folder.0.join(HELPER))
            .current_dir(self.folder.0.parent().unwrap())
            .arg("--apply-update")
            .arg(std::process::id().to_string())
            .arg(&self.tag)
            .arg(&self.hash)
            .spawn()
            .map_err(io)?;
        // The restarted recorder owns cleanup from here.
        std::mem::forget(self.folder);

        Ok(())
    }
}

fn wait_for_exit(pid: u32) -> Result<()> {
    // SAFETY: wait only on a process handle opened for synchronization.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return if GetLastError() == ERROR_INVALID_PARAMETER {
                Ok(())
            } else {
                Err("Could not wait for DUMMY:rec to exit.".into())
            };
        }
        let result = WaitForSingleObject(handle, 60000);
        CloseHandle(handle);
        if result != WAIT_OBJECT_0 {
            return Err("DUMMY:rec is still running. Update cancelled.".into());
        }
    }
    Ok(())
}

fn replace(
    dir: &Path,
    target: &Path,
    version: &str,
    hash: &str,
    start: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let candidate = dir.join(EXE);
    let backup = dir.join(OLD);
    let (guard, old) = locked(target)?;
    let old_hash = sha256(&old)?;
    if old != fs::read(dir.join(HELPER)).map_err(io)? {
        return Err("The installed application changed during the download.".into());
    }
    let next = verify(&candidate, hash, version)?;
    write_new(&backup, &old)?;
    let prior = verify(&backup, &old_hash, CURRENT)?;
    drop((guard, next));
    // Same-volume replacement leaves the original in place on rename failure.
    fs::rename(&candidate, target).map_err(io)?;
    let launch = verify(target, hash, version).and_then(|_guard| start());
    if let Err(e) = launch {
        drop(prior);
        fs::rename(&backup, target)
            .map_err(|error| format!("{e} Restore {} manually ({error}).", backup.display()))?;
        return Err(format!("{e} Restored the previous version."));
    }
    Ok(())
}

fn event_name(stage: &str) -> Vec<u16> {
    format!("Local\\DUMMY-rec-ready-{stage}\0")
        .encode_utf16()
        .collect()
}

fn create_event(stage: &str) -> Result<OwnedHandle> {
    let name = event_name(stage);
    // SAFETY: the event name is NUL terminated. Each non-null handle is
    // transferred exactly once and stays valid for the duration of the wait.
    let ready = unsafe {
        let handle = CreateEventW(null_mut(), 1, 0, name.as_ptr());
        if handle.is_null() {
            return Err(io(std::io::Error::last_os_error()));
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let event = OwnedHandle::from_raw_handle(handle);
        if exists {
            return Err("Update startup event already exists.".into());
        }
        event
    };
    Ok(ready)
}

fn wait_for_ready(ready: &OwnedHandle, child: &std::process::Child, timeout: u32) -> u32 {
    let handles = [ready.as_raw_handle(), child.as_raw_handle()];
    // SAFETY: both handles remain owned and open. If both are signaled,
    // the ready event has priority, including an immediate normal close.
    unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout) }
}

// A late installer cannot proceed without the second signal. On timeout,
// return control to the recorder without terminating setup or another app.
fn start_setup(stage: &str, command: &mut Command, timeout: u32) -> Result<()> {
    let ready = create_event(stage)?;
    let accepted = create_event(&format!("accept-{stage}"))?;
    let mut child = command.spawn().map_err(io)?;
    let outcome = wait_for_ready(&ready, &child, timeout);
    if outcome == WAIT_OBJECT_0 {
        // SAFETY: accepted owns a live event handle for the whole call.
        if unsafe { SetEvent(accepted.as_raw_handle()) } != 0 {
            return Ok(());
        }
        return Err(io(std::io::Error::last_os_error()));
    }
    if outcome == WAIT_TIMEOUT {
        // Setup may still have its own image locked. Retry cleanup once it exits.
        let dir = env::temp_dir().join(stage);
        let _ = thread::Builder::new()
            .name("expired setup cleanup".into())
            .spawn(move || {
                if child.wait().is_ok() {
                    cleanup(&dir);
                }
            });
        return Err("Setup timed out. The recorder is still open. Close setup and retry.".into());
    }
    Err("Setup cancelled or unable to start. The recorder is still open. Retry or run setup manually from GitHub.".into())
}

// Only the portable rollback helper waits indefinitely. It must never
// replace or roll back an executable while the new process is still live.
fn start_confirmed(stage: &str, command: &mut Command) -> Result<std::process::Child> {
    let ready = create_event(stage)?;
    let child = command.spawn().map_err(io)?;
    let outcome = wait_for_ready(&ready, &child, INFINITE);
    if outcome == WAIT_OBJECT_0 {
        Ok(child)
    } else if outcome == WAIT_OBJECT_0 + 1 {
        Err("The updated recorder exited before startup completed.".into())
    } else {
        Err(io(std::io::Error::last_os_error()))
    }
}

fn signal_ready(stage: &str) -> bool {
    let name = event_name(stage);
    // SAFETY: the string is NUL terminated and the event is closed by its owner.
    unsafe {
        let handle = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
        if handle.is_null() {
            return false;
        }
        let event = OwnedHandle::from_raw_handle(handle);
        SetEvent(event.as_raw_handle()) != 0
    }
}

fn apply(exe: &Path, args: &[String]) -> Result<()> {
    let dir = exe.parent().ok_or("Invalid updater location.")?;
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| stage_name(n))
        .ok_or("Invalid updater folder.")?;
    if !local(dir) || exe.file_name().unwrap() != HELPER || args.len() != 4 {
        return Err("Invalid updater invocation.".into());
    }
    let tag = &args[2];
    let v = parse_tag(tag)?;
    if args[3].len() != 64 || !args[3].bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid update checksum.".into());
    }
    if !v.pre.is_empty() || v <= semver::Version::parse(CURRENT).unwrap() {
        return Err("Invalid update version.".into());
    }
    let target = dir.parent().ok_or("Invalid install location.")?.join(EXE);
    wait_for_exit(args[1].parse().map_err(|_| "Invalid process.")?)?;
    let result = replace(dir, &target, &tag[1..], &args[3], || {
        start_confirmed(name, Command::new(&target).args(["--updated", name])).map(drop)
    });
    if let Err(error) = result {
        // Only launch the known original on failure, never a suspect image.
        let (_guard, old) = locked(&target)?;
        if old != fs::read(exe).map_err(io)? {
            return Err(error);
        }
        Command::new(&target)
            .args(["--update-failed", name])
            .spawn()
            .map_err(io)?;
    }
    Ok(())
}

// Early dispatch bypasses all audio, settings and update checks in the helper.
pub(crate) fn dispatch() -> bool {
    let args: Vec<_> = env::args_os()
        .skip(1)
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let Some(flag) = args.first() else {
        return false;
    };
    let Ok(exe) = env::current_exe() else {
        return flag == "--apply-update";
    };
    if flag == "--apply-update" {
        if let Err(e) = apply(&exe, &args) {
            use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
            let msg: Vec<u16> = e.encode_utf16().chain([0]).collect();
            // SAFETY: both strings remain valid for the modal error message.
            unsafe {
                MessageBoxW(
                    null_mut(),
                    msg.as_ptr(),
                    w!("DUMMY:rec update"),
                    MB_ICONERROR,
                );
            }
        }
        return true;
    }
    false
}

pub(crate) fn startup_complete() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut args = env::args_os().skip(1);
        let (Some(flag), Some(stage), None) = (args.next(), args.next(), args.next()) else {
            return;
        };
        let Some(name) = stage.to_str().filter(|n| stage_name(n)) else {
            return;
        };
        let Ok(exe) = env::current_exe() else { return };
        if flag == "--updated" {
            if !signal_ready(name) {
                return; // Keep the backup if the helper cannot be reached.
            }
        } else if flag != "--update-failed" && flag != "--upgraded" && flag != "--setup-failed" {
            return;
        }
        let dir = if flag == "--upgraded" || flag == "--setup-failed" {
            env::temp_dir().join(name)
        } else {
            exe.parent().unwrap().join(name)
        };
        let _ = thread::Builder::new()
            .name("update cleanup".into())
            .spawn(move || {
                for _ in 0..60 {
                    cleanup(&dir);
                    if !dir.exists() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(150));
                }
            });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::Temp;
    #[test]
    fn bad_images_and_wrong_versions_never_reach_launch() {
        let temp = Temp::new();
        let file = temp.0.join(EXE);
        fs::write(&file, b"not an executable").unwrap();
        assert!(verify(&file, &sha256(b"not an executable").unwrap(), CURRENT).is_err());
        let me = env::current_exe().unwrap();
        let hash = sha256(&fs::read(&me).unwrap()).unwrap();
        assert!(verify(&me, "incorrect", CURRENT).is_err());
        assert!(verify(&me, &hash, "99.9.9").is_err());
        verify(&me, &hash, CURRENT).unwrap();
        assert!(stage_at(&file, b"bad", "bad", "v1.0.0").is_err());
        assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 1);
        assert!(!stage_name(".dummy-update-../DUMMY-rec.exe"));
        let mut p = file.metadata().unwrap().permissions();
        let original = p.clone();
        p.set_readonly(true);
        fs::set_permissions(&file, p).unwrap();
        let error = stage_at(&file, b"bad", "bad", "v1.0.0").err();
        fs::set_permissions(&file, original).unwrap();
        assert_eq!(error.as_deref(), Some(READ_ONLY));
    }

    #[test]
    fn setup_preserves_scope_and_requires_managed_copy() {
        let t = Temp::new();
        let home = t.0.join("test install");
        fs::create_dir(&home).unwrap();
        let folder = Folder(new_folder(&t.0).unwrap());
        assert!(setup_command(&home, &folder.0).is_err());
        fs::write(home.join(EXE), []).unwrap();
        fs::write(home.join("DUMMY-rec.install"), []).unwrap();
        for (scope, expected) in [("user", "/CURRENTUSER"), ("machine", "/ALLUSERS")] {
            fs::write(home.join("DUMMY-rec.scope"), scope).unwrap();
            let command = setup_command(&home, &folder.0).unwrap();
            assert_eq!(command.get_program(), folder.0.join(SETUP));
            let args: Vec<_> = command.get_args().map(|s| s.to_str().unwrap()).collect();
            assert_eq!(
                &args[..4],
                &["/SILENT", "/NORESTART", "/SUPPRESSMSGBOXES", expected]
            );
            assert_eq!(args.len(), 6);
            assert_eq!(args[4], format!("/DIR={}", home.display()));
            assert!(
                args.iter()
                    .any(|arg| arg.strip_prefix("/DUMMYUPDATE=").is_some_and(stage_name))
            );
        }
        fs::write(home.join("DUMMY-rec.scope"), "invalid").unwrap();
        assert!(setup_command(&home, &folder.0).is_err());
    }

    fn startup_fixture(exe: &Path) -> Command {
        let mut command = Command::new(exe);
        command
            .args([
                "--ignored",
                "--exact",
                "update::install::tests::startup_child",
            ])
            .env_remove("DUMMY_REC_DELAY_SETUP")
            .env_remove("DUMMY_REC_TEST_READY")
            .stdout(std::process::Stdio::null());
        command
    }

    #[test]
    fn setup_cancellation_keeps_recorder_and_removes_temporary_files() {
        let temp = Temp::new();
        let folder = Folder(new_folder(&temp.0).unwrap());
        let path = folder.0.join(SETUP);
        fs::write(&path, b"fixture").unwrap();
        let command = startup_fixture(&env::current_exe().unwrap());
        let setup = Setup {
            _candidate: locked(&path).unwrap().0,
            folder,
            command,
        };
        assert!(setup.launch().is_err());
        assert!(!path.exists());
    }

    #[test]
    fn installer_timeout_returns_control_and_rejects_late_signal() {
        let t = Temp::new();
        let folder = Folder(new_folder(&t.0).unwrap());
        let stage = folder.0.file_name().unwrap().to_str().unwrap();
        let mut child = startup_fixture(&env::current_exe().unwrap());
        child.env("DUMMY_REC_DELAY_SETUP", "1");
        let error = start_setup(stage, &mut child, 10).unwrap_err();
        assert!(error.contains("timed out"));
        assert!(!signal_ready(stage));
        assert!(!signal_ready(&format!("accept-{stage}")));
    }

    #[test]
    #[ignore = "subprocess fixture for Windows update handoff tests"]
    fn startup_child() {
        if env::var_os("DUMMY_REC_DELAY_SETUP").is_some() {
            thread::sleep(Duration::from_millis(250));
        }
        if let Ok(stage) = env::var("DUMMY_REC_TEST_READY") {
            assert!(stage_name(&stage));
            assert!(signal_ready(&stage));
        }
    }

    #[test]
    fn verified_swap_locked_destination_and_failed_restart_rollback() {
        let original = fs::read(env::current_exe().unwrap()).unwrap();
        // Distinguish a new artifact while retaining valid native version resources.
        let mut updated = original.clone();
        updated.extend_from_slice(b"fixture overlay");
        let hash = sha256(&updated).unwrap();
        for mode in ["locked", "changed", "rollback", "early_exit", "success"] {
            // Never replace an image just executed by a previous test case.
            let temp = Temp::new();
            let target = temp.0.join(EXE);
            let settings = temp.0.join("settings.json");
            let audio = temp.0.join("Recordings");
            fs::create_dir(&audio).unwrap();
            fs::write(audio.join("saved.wav"), b"saved").unwrap();
            fs::write(&settings, b"original preferences").unwrap();
            fs::write(&target, &original).unwrap();
            let dir = Folder(new_folder(&temp.0).unwrap());
            write_new(&dir.0.join(HELPER), &original).unwrap();
            write_new(
                &dir.0.join(EXE),
                if mode == "changed" {
                    &original
                } else {
                    &updated
                },
            )
            .unwrap();
            let guard = (mode == "locked").then(|| {
                File::options()
                    .read(true)
                    .share_mode(FILE_SHARE_READ)
                    .open(&target)
                    .unwrap()
            });
            let result = replace(&dir.0, &target, CURRENT, &hash, || {
                assert!(matches!(mode, "rollback" | "early_exit" | "success"));
                assert_eq!(fs::read(dir.0.join(OLD)).unwrap(), original);
                assert!(fs::read(&target).unwrap() == updated);
                if mode == "rollback" {
                    Err("fixture restart failed".into())
                } else {
                    let stage = dir.0.file_name().unwrap().to_str().unwrap();
                    let mut child = startup_fixture(&target);
                    if mode == "success" {
                        child.env("DUMMY_REC_TEST_READY", stage);
                    }
                    // Readiness precedes process exit. Reap the fixture before deleting its EXE.
                    let mut started = start_confirmed(stage, &mut child)?;
                    assert!(started.wait().unwrap().success());
                    Ok(())
                }
            });
            drop(guard);
            if mode == "early_exit" {
                assert!(
                    result
                        .as_ref()
                        .unwrap_err()
                        .contains("before startup completed")
                );
            }
            if mode == "rollback" || mode == "early_exit" {
                assert!(result.as_ref().unwrap_err().contains("Restored"));
            }
            assert_eq!(result.is_ok(), mode == "success", "{mode} {result:?}");
            assert!(
                fs::read(&target).unwrap()
                    == if mode == "success" {
                        &updated
                    } else {
                        &original
                    }
                    .as_slice()
            );
            assert_eq!(fs::read(&settings).unwrap(), b"original preferences");
            assert_eq!(fs::read(audio.join("saved.wav")).unwrap(), b"saved");
            drop(dir);
            assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 3);
        }
    }
}
