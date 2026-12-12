use ::windows::{
    Win32::{
        System::Com::*,
        UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    core::{HSTRING, w},
};
use std::{io, path::Path};

fn shell(work: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    // SAFETY: Each action runs on a fresh worker. All shell interfaces are
    // released on that thread before balancing its COM initialization.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(io::Error::other)?;
        let result = work();
        CoUninitialize();
        result
    }
}

pub fn open_path(path: &Path) -> io::Result<()> {
    shell(|| {
        let path = HSTRING::from(path.as_os_str());
        // SAFETY: the path is NUL terminated and remains live throughout the call.
        let result = unsafe { ShellExecuteW(None, w!("open"), &path, None, None, SW_SHOWNORMAL) };
        if result.0 as isize <= 32 {
            return Err(io::Error::other(
                "Windows couldn't open the folder or audio file. Check the default player.",
            ));
        }
        Ok(())
    })
}

pub fn recycle_folder(path: &Path) -> io::Result<()> {
    shell(|| {
        let name = HSTRING::from(path.as_os_str());
        // SAFETY: COM is initialized on this thread. The operation owns the
        // shell item until PerformOperations returns. Never retry as a direct delete.
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)
                .map_err(io::Error::other)?;
            op.SetOperationFlags(
                FOFX_RECYCLEONDELETE | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI,
            )
            .map_err(io::Error::other)?;
            let item: IShellItem =
                SHCreateItemFromParsingName(&name, None).map_err(io::Error::other)?;
            op.DeleteItem(&item, None).map_err(io::Error::other)?;
            op.PerformOperations().map_err(io::Error::other)?;
            if op
                .GetAnyOperationsAborted()
                .map_err(io::Error::other)?
                .as_bool()
                || path.try_exists()?
            {
                return Err(io::Error::other(
                    "Windows did not recycle this folder. Close any open files and try again.",
                ));
            }
        }
        Ok(())
    })
}
