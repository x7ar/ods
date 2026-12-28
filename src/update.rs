//! Looks for a newer version on GitHub, and installs it once the user has said yes.
use crate::ui;
use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::core::*;

/// Where the project lives: "owner/name".
pub const PROJECT: &str = "x7ar/ods";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const INSTALLER: &str = "RecorderSetup.exe";
/// Far more than an installer needs, and little enough to hold in memory.
const MOST: usize = 500_000_000;

/// A version newer than this one.
#[derive(Clone, Debug, PartialEq)]
pub struct New {
    pub version: String,
    url: String,
    size: usize,
    sha256: String,
}

pub enum News {
    /// What a look at GitHub found. The flag says that the user asked for it.
    Looked(std::result::Result<Option<New>, String>, bool),
    /// Still running afterwards means that the update did not work.
    Failed(String),
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.trim_start_matches('v').split('.').map(|n| n.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// What GitHub says about the latest release, if it is newer than `mine` and complete.
fn read(answer: &[u8], mine: &str) -> Option<New> {
    let all: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let version = numbers(all["tag_name"].as_str()?)?;
    let file = all["assets"].as_array()?.iter().find(|a| a["name"] == INSTALLER)?;
    let (url, sha256) = (file["browser_download_url"].as_str()?, file["digest"].as_str()?.strip_prefix("sha256:")?);
    let size = file["size"].as_u64()? as usize;
    // Nothing from anywhere else is ever run.
    let ours = url.starts_with(&format!("https://github.com/{PROJECT}/releases/download/"));
    (ours && size <= MOST && numbers(mine)? < version).then(|| New {
        version: version.map(|n| n.to_string()).join("."),
        url: url.into(),
        size,
        sha256: sha256.to_lowercase(),
    })
}

/// Closes what WinHTTP opened.
struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void) -> Result<Handle> {
        if h.is_null() { Err(Error::from_thread()) } else { Ok(Handle(h)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

/// Fetches a file over HTTPS. Windows checks the certificate and follows only secure redirects.
fn get(url: &str, mut progress: impl FnMut(usize)) -> std::result::Result<Vec<u8>, String> {
    let (host, path) = url.strip_prefix("https://").and_then(|u| u.split_once('/')).ok_or(url)?;
    let path = format!("/{path}");
    let mut work = || -> Result<(u32, Vec<u8>)> {
        unsafe {
            let session = Handle::new(WinHttpOpen(w!("Recorder"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
            WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 30_000)?;
            let server = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), 443, 0))?;
            let none = std::ptr::null();
            let request =
                Handle::new(WinHttpOpenRequest(server.0, w!("GET"), &HSTRING::from(&path), None, None, none, WINHTTP_FLAG_SECURE))?;
            WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
            let (mut status, mut n) = (0u32, 4);
            let what = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
            WinHttpQueryHeaders(request.0, what, None, Some(&raw mut status as _), &mut n, std::ptr::null_mut())?;
            let (mut all, mut part) = (Vec::new(), vec![0u8; 1 << 16]);
            loop {
                WinHttpReadData(request.0, part.as_mut_ptr() as _, part.len() as u32, &mut n)?;
                if n == 0 || all.len() > MOST {
                    return Ok((status, all));
                }
                all.extend(&part[..n as usize]);
                progress(all.len());
            }
        }
    };
    match work() {
        Ok((200, all)) => Ok(all),
        Ok((status, _)) => Err(format!("GitHub: {status}")),
        // WinHTTP's own errors have no text in Windows' usual list.
        Err(e) => Err(format!("{} ({})", crate::lang::tr("ما قدرت أوصل لـ GitHub. تأكد من الإنترنت."), e.code().0 & 0xffff)),
    }
}

fn sha256(data: &[u8]) -> String {
    let mut hash = [0u8; 32];
    let _ = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

fn file() -> PathBuf {
    std::env::temp_dir().join(INSTALLER)
}

pub fn look(asked: bool, tell: impl FnOnce(News) + Send + 'static) {
    std::thread::spawn(move || {
        // Left behind by the last update.
        let _ = std::fs::remove_file(file());
        let answer = get(&format!("https://api.github.com/repos/{PROJECT}/releases/latest"), |_| {});
        tell(News::Looked(answer.map(|a| read(&a, VERSION)), asked));
    });
}

/// Downloads the installer and runs it. It closes this program, and opens the new one when it is done.
pub fn install(new: New, tell: impl FnOnce(News) + Send + 'static) {
    std::thread::spawn(move || {
        let done = (|| {
            let mut shown = 0;
            let data = get(&new.url, |n| {
                let percent = n * 100 / new.size.max(1);
                if percent != shown {
                    shown = percent;
                    ui::later(move |u| u.updating = Some(percent.min(100)));
                }
            })?;
            if data.len() != new.size || sha256(&data) != new.sha256 {
                return Err(crate::lang::tr("الملف وصل ناقص أو متغير. حاول مرة ثانية.").to_string());
            }
            std::fs::write(file(), data).map_err(|e| e.to_string())?;
            let here = std::env::current_exe().map_err(|e| e.to_string())?;
            let here = here.parent().ok_or("?")?;
            let out = Command::new(file())
                .args(["--silent", "--launch", "--no-desktop", "--dir"])
                .arg(here)
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .map_err(|e| e.to_string())?;
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        })();
        if let Err::<(), String>(e) = done {
            tell(News::Failed(e));
        }
    });
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_only_newer_complete_releases() {
        let hash = "AB".repeat(32);
        let answer = |tag: &str, url: &str, digest: &str| {
            format!(
                r#"{{"tag_name":"{tag}","assets":[{{"name":"x"}},{{"name":"{INSTALLER}","size":5,"browser_download_url":"{url}","digest":{digest}}}]}}"#
            )
        };
        let ours = format!("https://github.com/{PROJECT}/releases/download/v1.10.0/{INSTALLER}");
        let digest = format!(r#""sha256:{hash}""#);
        let good = answer("v1.10.0", &ours, &digest);
        let new = read(good.as_bytes(), "1.9.3").unwrap();
        assert_eq!((new.version.as_str(), new.sha256), ("1.10.0", hash.to_lowercase()));
        for mine in ["1.10.0", "1.10.1", "2.0.0"] {
            assert_eq!(read(good.as_bytes(), mine), None, "{mine}");
        }
        for bad in [answer("v2.0.0", "https://example.com/a.exe", &digest), answer("v2.0.0", &ours, "null"), answer("beta", &ours, &digest)]
        {
            assert_eq!(read(bad.as_bytes(), "1.0.0"), None, "{bad}");
        }
        assert_eq!(read(br#"{"message":"Not Found"}"#, "1.0.0"), None);
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
