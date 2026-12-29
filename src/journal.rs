//! recorder.log: what happened and when, so that trouble on somebody's computer can be followed from this
//! one file. It holds names of programs and files, but nothing the user typed into a layer.
use crate::beside_program;
use crate::config::{Codec, Config};
use crate::record::codec;
use crate::record::screens::Screen;
use std::io::Write;
use std::path::Path;
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Diagnostics::Debug::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::SystemInformation::*;
use windows::core::*;

pub const FILE: &str = "recorder.log";
/// The one before it, when that had grown too long.
const OLD: &str = "recorder.old.log";
const LONGEST: u64 = 4 << 20;

pub fn log(text: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(beside_program(FILE)) {
        let t = unsafe { GetLocalTime() };
        let (day, time) = ((t.wYear, t.wMonth, t.wDay), (t.wHour, t.wMinute, t.wSecond, t.wMilliseconds));
        let stamp = format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}", day.0, day.1, day.2, time.0, time.1, time.2, time.3);
        // One write per line, so two screens logging at once do not mix.
        let _ = f.write_all(format!("{stamp} {}\n", text.replace('\n', " / ")).as_bytes());
    }
}

/// The program begins: notes what it runs on, and from now on also what makes it crash.
pub fn begin(cfg: &Config, screens: &[Screen]) {
    shorten(&beside_program(FILE), &beside_program(OLD));
    log(&format!("---- recorder {} begins", crate::update::VERSION));
    std::panic::set_hook(Box::new(|p| {
        let thread = std::thread::current();
        log(&format!("PANIC in thread {}: {p}", thread.name().unwrap_or("?")));
    }));
    unsafe { SetUnhandledExceptionFilter(Some(crashed)) };
    log(&format!("screens: {}", describe(screens)));
    log(&format!("settings: {}", cfg.lines().join(" | ")));
    let folder = cfg.folder.clone();
    // Asking the graphics card takes a while.
    std::thread::spawn(move || log(&computer(&folder)));
}

/// Starts a new file when this one is too long, and keeps one old one.
fn shorten(file: &Path, old: &Path) {
    if std::fs::metadata(file).is_ok_and(|m| m.len() > LONGEST) {
        let _ = std::fs::rename(file, old);
    }
}

pub fn describe(screens: &[Screen]) -> String {
    let one = |(i, s): (usize, &Screen)| {
        let r = s.rect;
        format!("{} is {}x{} {} Hz at {},{}", i + 1, r.right - r.left, r.bottom - r.top, s.refresh, r.left, r.top)
    };
    screens.iter().enumerate().map(one).collect::<Vec<_>>().join(" | ")
}

/// What differs between two sets of settings, for the log.
pub fn changes(old: &Config, new: &Config) -> Vec<String> {
    old.lines()
        .iter()
        .zip(new.lines())
        .filter(|(a, b)| *a != b)
        .map(|(a, b)| format!("setting {a} -> {}", b.split_once(" = ").map_or("", |b| b.1)))
        .collect()
}

fn computer(folder: &Path) -> String {
    const GIB: u64 = 1 << 30;
    let mut v = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let mut free = 0;
    let _ = unsafe {
        (RtlGetVersion(&mut v), GlobalMemoryStatusEx(&mut m), GetDiskFreeSpaceExW(&HSTRING::from(folder), Some(&mut free), None, None))
    };
    let cores = std::thread::available_parallelism().map_or(0, |n| n.get());
    let codecs: Vec<_> = Codec::ALL.iter().filter(|c| codec::available().contains(&c.0)).map(|c| c.1).collect();
    format!(
        "computer: Windows {}.{}.{} | {} | {cores} threads, {} of {} GB memory free | {} GB free in {} | encodes {}",
        v.dwMajorVersion,
        v.dwMinorVersion,
        v.dwBuildNumber,
        cards().unwrap_or_default().join(" + "),
        m.ullAvailPhys / GIB,
        m.ullTotalPhys.div_ceil(GIB),
        free / GIB,
        folder.display(),
        codecs.join(", ")
    )
}

/// The graphics cards and the versions of their drivers.
fn cards() -> Result<Vec<String>> {
    let mut list = vec![];
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for i in 0.. {
            let Ok(card) = factory.EnumAdapters1(i) else { break };
            let d = card.GetDesc1()?;
            let name = String::from_utf16_lossy(&d.Description);
            let v = card.CheckInterfaceSupport(&IDXGIDevice::IID).unwrap_or(0) as u64;
            let version = [48, 32, 16, 0].map(|b| (v >> b & 0xffff).to_string()).join(".");
            list.push(format!("{} driver {version}", name.trim_end_matches('\0')));
            // One card can be there once for each program that adds screens to it.
            list.dedup();
        }
    }
    Ok(list)
}

/// The last thing that runs when something, a driver perhaps, brings the program down.
unsafe extern "system" fn crashed(info: *const EXCEPTION_POINTERS) -> i32 {
    unsafe {
        if let Some(e) = info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) {
            let (mut module, mut path) = (Default::default(), [0u16; 260]);
            let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
            let _ = GetModuleHandleExW(flags, PCWSTR(e.ExceptionAddress as _), &mut module);
            let n = GetModuleFileNameW(Some(module), &mut path) as usize;
            let at = (e.ExceptionAddress as usize).wrapping_sub(module.0 as usize);
            log(&format!("CRASH {:#x} in {}+{at:#x}", e.ExceptionCode.0, String::from_utf16_lossy(&path[..n])));
        }
    }
    // Windows goes on with what it always does then.
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_log_makes_room() {
        let dir = std::env::temp_dir().join(format!("recorder-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (file, old) = (dir.join("a"), dir.join("b"));
        std::fs::write(&file, "short").unwrap();
        shorten(&file, &old);
        assert!(file.exists() && !old.exists());
        std::fs::write(&file, vec![b' '; LONGEST as usize + 1]).unwrap();
        shorten(&file, &old);
        assert!(!file.exists() && old.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn changed_settings_are_named_but_layers_stay_private() {
        let old = Config::default();
        let layers = vec![crate::studio::Layer::new(1, crate::studio::Kind::Text, "secret")];
        let new = Config { quality: old.quality + 1, layers, ..Config::default() };
        let all = changes(&old, &new);
        assert_eq!(all[0], format!("setting quality = {} -> {}", old.quality, old.quality + 1));
        assert_eq!(all[1..], ["setting layers = 0 -> 1"]);
        assert!(!new.lines().join(" ").contains("secret"));
    }
}
