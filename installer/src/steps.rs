//! What installing and removing do to the computer. Everything belongs to the current user, so no
//! administrator is needed.
use crate::lang::tr;
use crate::pack;
use std::fs;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{GetUserDefaultLangID, GetUserDefaultUILanguage};
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayoutList, HKL};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub type Res<T> = std::result::Result<T, String>;

const NAME: &str = "ODS";
pub const PROGRAM: &str = "ods.exe";
const REMOVER: &str = "uninstall.exe";
const SETTINGS: &str = "ods.ini";
/// What the program was called up to 1.8.0: its shortcuts, and its files with their names of today.
const OLD_NAMES: [&str; 2] = ["المسجل", "Recorder"];
const OLD_PROGRAM: &str = "recorder.exe";
const OLD_SETTINGS: &str = "recorder.ini";
const OLD_LOGS: [(&str, &str); 2] = [("recorder.log", "ods.log"), ("recorder.old.log", "ods.old.log")];
/// It keeps its old name, by which an installed version is found.
const KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Recorder");
/// Everything the program and this installer put in the program's folder.
const FILES: [&str; 9] =
    [PROGRAM, "ffmpeg.exe", "ffmpeg-LICENSE.txt", "ffmpeg-README.txt", SETTINGS, "ods.ini.new", "ods.log", "ods.old.log", OLD_PROGRAM];
const FOLDERS: [&str; 3] = ["edits", "edit-cache", "sounds"];
/// Windows 11: the window's icons and the capture without a coloured border came with it.
const OLDEST: u32 = 22000;

pub struct Plan {
    pub program: PathBuf,
    pub clips: PathBuf,
    pub desktop: bool,
    /// Start with Windows.
    pub autostart: bool,
    /// The language of the program; this window follows it.
    pub english: bool,
}

fn known(folder: &GUID) -> PathBuf {
    unsafe {
        let Ok(p) = SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None) else { return std::env::temp_dir() };
        let path = p.to_string().unwrap_or_default().into();
        CoTaskMemFree(Some(p.0 as _));
        path
    }
}

impl Plan {
    /// Where it is installed already, or the usual places.
    pub fn new() -> Plan {
        let program = installed().unwrap_or_else(|| known(&FOLDERID_UserProgramFiles).join("ODS"));
        let read = |name| fs::read_to_string(program.join(name));
        let old = read(SETTINGS).or_else(|_| read(OLD_SETTINGS)).unwrap_or_default();
        Plan {
            clips: setting(&old, "folder").map_or_else(|| known(&FOLDERID_Videos).join("ODS"), PathBuf::from),
            autostart: setting(&old, "autostart") != Some("no"),
            english: setting(&old, "language").map_or_else(|| old.is_empty() && !arabic(), |l| l == "en"),
            program,
            desktop: true,
        }
    }
}

/// Whether somebody here reads Arabic: it is the language of Windows, its region or a keyboard.
fn arabic() -> bool {
    const ARABIC: u16 = 1;
    let mut keyboards = [HKL::default(); 16];
    unsafe {
        let n = GetKeyboardLayoutList(Some(&mut keyboards)) as usize;
        let known = keyboards[..n].iter().map(|k| k.0 as usize as u16).chain([GetUserDefaultUILanguage(), GetUserDefaultLangID()]);
        known.into_iter().any(|l| l & 0x3ff == ARABIC)
    }
}

/// The value of one line in the program's settings.
fn setting<'a>(settings: &'a str, key: &str) -> Option<&'a str> {
    settings.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim())
}

/// The same settings with another value in one line.
fn with_setting(settings: &str, key: &str, value: &str) -> String {
    let line = format!("{key} = {value}");
    let is = |l: &str| l.split_once('=').is_some_and(|(k, _)| k.trim() == key);
    let mut lines: Vec<&str> = settings.trim_start_matches('\u{feff}').lines().collect();
    match lines.iter().position(|l| is(l)) {
        Some(i) => lines[i] = &line,
        None => lines.insert(0, &line),
    }
    lines.join("\n") + "\n"
}

fn installed() -> Option<PathBuf> {
    let mut text = [0u16; 1024];
    let mut size = size_of_val(&text) as u32;
    let got = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, KEY, w!("InstallLocation"), RRF_RT_REG_SZ, None, Some(text.as_mut_ptr() as _), Some(&mut size))
    };
    got.is_ok().then(|| String::from_utf16_lossy(&text[..(size as usize / 2).saturating_sub(1)]).into())
}

/// Whether the program can work on this computer.
fn check() -> Res<()> {
    let mut v = OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
    unsafe {
        let _ = RtlGetVersion(&mut v);
        if v.dwBuildNumber < OLDEST {
            return Err(tr("ODS يحتاج ويندوز 11.").into());
        }
        // Windows "N" comes without it.
        if LoadLibraryExW(w!("mfreadwrite.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).is_err() {
            return Err(tr("ويندوز ناقصه Media Feature Pack. ثبته من الإعدادات > النظام > الميزات الاختيارية، وبعدها حاول مرة ثانية.").into());
        }
    }
    Ok(())
}

/// Asks a running program to finish its files and end.
fn close() -> Res<()> {
    unsafe {
        let Ok(h) = FindWindowW(w!("recorder"), None) else { return Ok(()) };
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let ended = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).is_ok_and(|p| {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            let done = WaitForSingleObject(p, 30_000) == WAIT_OBJECT_0;
            let _ = CloseHandle(p);
            done
        });
        if ended {
            Ok(())
        } else {
            Err(tr("ODS شغال الحين. سكّره من أيقونته جنب الساعة وحاول مرة ثانية.").into())
        }
    }
}

/// Takes the settings over from a version before the new name. That one keeps its own until
/// everything is in place, so it can go on if this fails.
fn copy_old(dir: &Path) -> Res<()> {
    let old = dir.join(OLD_SETTINGS);
    if old.exists() { fs::copy(&old, dir.join(SETTINGS)).map(|_| ()).map_err(|e| format!("{}: {e}", old.display())) } else { Ok(()) }
}

/// What is left of that version, once this one is there.
fn remove_old(dir: &Path) {
    [OLD_SETTINGS, OLD_PROGRAM].iter().for_each(|f| _ = fs::remove_file(dir.join(f)));
    OLD_LOGS.iter().for_each(|(old, new)| _ = fs::rename(dir.join(old), dir.join(new)));
}

fn shortcuts(name: &str) -> [PathBuf; 2] {
    [&FOLDERID_Programs, &FOLDERID_Desktop].map(|f| known(f).join(format!("{name}.lnk")))
}

fn shortcut(at: &Path, program: &Path) -> Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(program))?;
        link.SetWorkingDirectory(&HSTRING::from(program.parent().unwrap_or(program)))?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
    }
}

/// The entry in Windows' own list of installed programs.
fn register(dir: &Path) -> Res<()> {
    let size: u64 = FILES.iter().filter_map(|f| fs::metadata(dir.join(f)).ok()).map(|m| m.len()).sum();
    let remover = format!("\"{}\" --uninstall", dir.join(REMOVER).display());
    let texts = [
        (w!("DisplayName"), NAME.to_string()),
        (w!("DisplayVersion"), env!("CARGO_PKG_VERSION").to_string()),
        (w!("DisplayIcon"), dir.join(PROGRAM).display().to_string()),
        (w!("InstallLocation"), dir.display().to_string()),
        (w!("QuietUninstallString"), format!("{remover} --silent")),
        (w!("UninstallString"), remover),
    ];
    let set = |name, kind: REG_VALUE_TYPE, data: *const u8, size: usize| unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, KEY, name, kind.0, Some(data as _), size as u32).ok().map_err(|e| e.message())
    };
    for (name, text) in texts {
        let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
        set(name, REG_SZ, text.as_ptr() as _, text.len() * 2)?;
    }
    for (name, n) in [(w!("EstimatedSize"), (size / 1024) as u32), (w!("NoModify"), 1), (w!("NoRepair"), 1)] {
        set(name, REG_DWORD, &n as *const u32 as _, 4)?;
    }
    Ok(())
}

pub fn install(plan: &Plan, mut progress: impl FnMut(f32)) -> Res<()> {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let (dir, me) = (&plan.program, std::env::current_exe().map_err(|e| e.to_string())?);
    check()?;
    let stub = pack::start(&me).map_err(|_| tr("ملف التثبيت ناقص. نزّله من جديد.").to_string())?;
    if !dir.is_absolute() || !plan.clips.is_absolute() {
        return Err(tr("المسار لازم يكون كامل، مثل D:\\ODS").into());
    }
    let failed = |what: &Path, e: std::io::Error| format!("{}: {e}", what.display());
    fs::create_dir_all(&plan.clips).map_err(|e| failed(&plan.clips, e))?;
    fs::create_dir_all(dir).map_err(|e| failed(dir, e))?;

    // Everything is unpacked before the installed version is touched.
    let mut files: Vec<(PathBuf, fs::File)> = Vec::new();
    let unpacked = pack::read(&me, |name, data, done| {
        let new = dir.join(format!("{name}.new"));
        if files.last().is_none_or(|(p, _)| *p != new) {
            files.push((new.clone(), fs::File::create(&new)?));
        }
        files.last_mut().unwrap().1.write_all(data)?;
        progress(done);
        Ok(())
    });
    let new: Vec<PathBuf> = files.into_iter().map(|f| f.0).collect();
    let replaced = unpacked
        .map_err(|e| failed(dir, e))
        .and_then(|_| close())
        .and_then(|_| copy_old(dir))
        .and_then(|_| new.iter().try_for_each(|n| fs::rename(n, n.with_extension("")).map_err(|e| failed(n, e))));
    if replaced.is_err() {
        new.iter().for_each(|n| _ = fs::remove_file(n));
    }
    replaced?;
    remove_old(dir);

    // The remover is this program without the files.
    let program = fs::File::open(&me).and_then(|f| {
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(f, stub), &mut bytes)?;
        fs::write(dir.join(REMOVER), bytes)
    });
    program.map_err(|e| failed(&dir.join(REMOVER), e))?;
    let settings = dir.join(SETTINGS);
    let text = with_setting(&fs::read_to_string(&settings).unwrap_or_default(), "folder", &plan.clips.display().to_string());
    let text = with_setting(&text, "autostart", if plan.autostart { "yes" } else { "no" });
    let text = with_setting(&text, "language", if plan.english { "en" } else { "ar" });
    fs::write(&settings, text).map_err(|e| failed(&settings, e))?;
    // The program knows how; should it fail, it tries again whenever the user opens it.
    let _ = Command::new(dir.join(PROGRAM)).arg(if plan.autostart { "--autostart" } else { "--no-autostart" }).status();
    // Those with an older name must not stay beside the new ones.
    let had = OLD_NAMES.map(shortcuts);
    let had_desktop = had.iter().any(|s| s[1].exists());
    had.iter().flatten().for_each(|s| _ = fs::remove_file(s));
    let [menu, desktop] = shortcuts(NAME);
    shortcut(&menu, &dir.join(PROGRAM)).map_err(|e| e.message())?;
    if plan.desktop || had_desktop {
        shortcut(&desktop, &dir.join(PROGRAM)).map_err(|e| e.message())?;
    }
    register(dir)
}

pub fn launch(dir: &Path) {
    // After an update that failed, the version before the new name may still be the one there is.
    let program = [PROGRAM, OLD_PROGRAM].map(|p| dir.join(p)).into_iter().find(|p| p.exists());
    let _ = program.map(|p| Command::new(p).current_dir(dir).spawn());
}

/// Removes the program from the folder this remover is in. Recordings stay.
pub fn uninstall() -> Res<()> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = me.parent().filter(|d| d.join(PROGRAM).exists()).ok_or(tr("ODS مو موجود في هذا المجلد."))?;
    close()?;
    let _ = Command::new(dir.join(PROGRAM)).arg("--no-autostart").status();
    fs::remove_file(dir.join(PROGRAM)).map_err(|e| format!("{PROGRAM}: {e}"))?;
    // Only what is ours: the user may have picked a folder with other things in it.
    FILES.iter().for_each(|f| _ = fs::remove_file(dir.join(f)));
    FOLDERS.iter().for_each(|f| _ = fs::remove_dir_all(dir.join(f)));
    shortcuts(NAME).iter().for_each(|s| _ = fs::remove_file(s));
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, KEY) };
    Ok(())
}

/// A running program cannot delete itself, so this happens a moment after it has ended.
pub fn vanish() {
    let Ok(me) = std::env::current_exe() else { return };
    let Some(dir) = me.parent() else { return };
    // `rmdir` leaves a folder that still has something in it.
    let line = format!("/d /c \"ping -n 3 127.0.0.1 >nul & del \"{}\" & rmdir \"{}\"\"", me.display(), dir.display());
    let _ = Command::new("cmd").raw_arg(line).current_dir(std::env::temp_dir()).creation_flags(CREATE_NO_WINDOW.0).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_version_keeps_its_settings() {
        let dir = std::env::temp_dir().join(format!("ods-names-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, text: &str| fs::write(dir.join(name), text).unwrap();
        let get = |name: &str| fs::read_to_string(dir.join(name)).ok();
        for (name, text) in [(OLD_PROGRAM, "x"), (OLD_SETTINGS, "mine"), ("recorder.log", "log")] {
            put(name, text);
        }
        copy_old(&dir).unwrap();
        assert_eq!([SETTINGS, OLD_SETTINGS, OLD_PROGRAM].map(get), ["mine", "mine", "x"].map(|t| Some(t.into())));
        remove_old(&dir);
        // The next update finds nothing old, and leaves the settings alone.
        copy_old(&dir).unwrap();
        remove_old(&dir);
        assert_eq!([SETTINGS, "ods.log", OLD_PROGRAM, OLD_SETTINGS].map(get), [Some("mine".into()), Some("log".into()), None, None]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keeps_other_settings() {
        let new = r"E:\REC";
        assert_eq!(with_setting("", "folder", new), "folder = E:\\REC\n");
        let old = "\u{feff}# مجلد الحفظ\r\nfolder = D:\\a = b\r\nfps = 60\r\n";
        assert_eq!((setting(old, "folder"), setting(old, "autostart")), (Some(r"D:\a = b"), None));
        assert_eq!(with_setting(old, "folder", new), "# مجلد الحفظ\nfolder = E:\\REC\nfps = 60\n");
    }
}
