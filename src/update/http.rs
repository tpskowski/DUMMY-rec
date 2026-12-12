use super::{API, Result};
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
use windows_sys::Win32::Networking::WinHttp::*;
use windows_sys::core::w;

struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: each successful WinHTTP call gives us one owned handle.
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
fn handle(p: *mut c_void) -> Result<Handle> {
    if p.is_null() {
        Err(offline())
    } else {
        Ok(Handle(p))
    }
}
fn offline() -> String {
    format!(
        "Could not reach GitHub. Check your connection and try again. ({})",
        std::io::Error::last_os_error()
    )
}
fn ok(result: i32) -> Result<()> {
    if result == 0 { Err(offline()) } else { Ok(()) }
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub(super) fn status(code: u32) -> Result<bool> {
    match code {
        200 => Ok(true),
        404 => Ok(false),
        403 | 429 => Err("GitHub denied or rate-limited this request. Try again later.".into()),
        _ => Err(format!("GitHub returned HTTP {code}. Try again later.")),
    }
}

pub(super) fn destination(url: &str, redirect: bool) -> Result<(&str, &str)> {
    let (host, path) = url
        .strip_prefix("https://")
        .and_then(|u| u.split_once('/'))
        .ok_or("Expected an HTTPS download.")?;
    let allowed = if redirect {
        host == "release-assets.githubusercontent.com" || host == "objects.githubusercontent.com"
    } else {
        url == API
            || (host == "github.com" && path.starts_with("tpskowski/DUMMY-rec/releases/download/"))
    };
    if !allowed
        || path.is_empty()
        || !path.bytes().all(|b| b.is_ascii_graphic())
        || path.contains(['\\', '#'])
    {
        return Err("Blocked an unexpected GitHub download location.".into());
    }
    Ok((host, path))
}

// Called only on a worker. Keep Windows certificate verification enabled;
// inspect redirects ourselves and never carry credentials or cookies.
pub(super) fn get(
    url: &str,
    limit: usize,
    progress: Option<&AtomicUsize>,
) -> Result<Option<Vec<u8>>> {
    let mut location = url.to_owned();
    // SAFETY: synchronous handles live through their requests, UTF-16 strings
    // are NUL terminated, and every output length is in bytes.
    unsafe {
        let session = handle(WinHttpOpen(
            w!("DUMMY-rec"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        ok(WinHttpSetTimeouts(session.0, 5000, 8000, 10000, 20000))?;
        for hop in 0..=2 {
            let (host, path) = destination(&location, hop != 0)?;
            let connection = handle(WinHttpConnect(session.0, wide(host).as_ptr(), 443, 0))?;
            let request = handle(WinHttpOpenRequest(
                connection.0,
                w!("GET"),
                wide(&format!("/{path}")).as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ))?;
            let flags = WINHTTP_DISABLE_REDIRECTS
                | WINHTTP_DISABLE_AUTHENTICATION
                | WINHTTP_DISABLE_COOKIES;
            ok(WinHttpSetOption(
                request.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&raw const flags).cast(),
                4,
            ))?;
            ok(WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0))?;
            ok(WinHttpReceiveResponse(request.0, null_mut()))?;
            let mut code = 0u32;
            let mut len = 4;
            ok(WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&raw mut code).cast(),
                &mut len,
                null_mut(),
            ))?;
            if matches!(code, 301 | 302 | 303 | 307 | 308) && url != API {
                let mut buf = [0u16; 8192];
                len = size_of_val(&buf) as u32;
                ok(WinHttpQueryHeaders(
                    request.0,
                    WINHTTP_QUERY_LOCATION,
                    null(),
                    buf.as_mut_ptr().cast(),
                    &mut len,
                    null_mut(),
                ))?;
                location = String::from_utf16(&buf[..len as usize / 2])
                    .map_err(|_| "Invalid GitHub redirect.")?;
                continue;
            }
            if !status(code)? {
                return Ok(None);
            }
            let mut data = Vec::new();
            let mut buf = [0u8; 65536];
            loop {
                let mut n = 0;
                ok(WinHttpReadData(
                    request.0,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &mut n,
                ))?;
                if n == 0 {
                    return Ok(Some(data));
                }
                if data.len() + n as usize > limit {
                    return Err("GitHub response exceeded its expected size.".into());
                }
                data.extend_from_slice(&buf[..n as usize]);
                if let Some(p) = progress
                    && p.fetch_max(data.len() * 100 / limit, Relaxed) == super::CANCELLED
                {
                    return Err("Cancelled.".into());
                }
            }
        }
    }
    Err("Too many download redirects.".into())
}
