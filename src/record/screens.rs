//! The connected screens.
use crate::log;
use std::sync::atomic::AtomicU32;
use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetCursorPos, GetWindowThreadProcessId, MONITORINFOF_PRIMARY};
use windows::core::*;

pub struct Screen {
    pub monitor: isize,
    pub primary: bool,
    pub refresh: u32,
    pub rect: RECT,
}

/// Lets our few milliseconds of GPU work run ahead of a game that is using the whole card;
/// without it recordings drop to about half their frame rate.
pub fn raise_gpu_priority() {
    let r = unsafe { D3DKMTSetProcessSchedulingPriorityClass(GetCurrentProcess(), D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH) };
    if r.is_err() {
        log(&format!("GPU priority not raised: {:#x}", r.0));
    }
}

/// Whether a program has this screen to itself, past everything else Windows shows. No capture from
/// outside gets its picture then, neither this one nor desktop duplication: only what lies behind it.
pub fn taken_over(screen: &Screen) -> bool {
    // Windows' optimised full screen calls itself exclusive as well, but can be captured.
    const TAKEN: NTSTATUS = NTSTATUS(0xC01E0006_u32 as i32); // STATUS_GRAPHICS_PRESENT_OCCLUDED
    unsafe {
        let mut i = MONITORINFOEXW::default();
        i.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(HMONITOR(screen.monitor as _), &mut i.monitorInfo).as_bool() {
            return false;
        }
        let dc = CreateDCW(None, PCWSTR(i.szDevice.as_ptr()), None, None);
        let mut a = D3DKMT_OPENADAPTERFROMHDC { hDc: dc, ..Default::default() };
        let opened = D3DKMTOpenAdapterFromHdc(&mut a);
        let _ = DeleteDC(dc);
        if opened.is_err() {
            return false;
        }
        let owner = D3DKMT_CHECKVIDPNEXCLUSIVEOWNERSHIP { hAdapter: a.hAdapter, VidPnSourceId: a.VidPnSourceId };
        let taken = D3DKMTCheckVidPnExclusiveOwnership(&owner) == TAKEN;
        let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: a.hAdapter });
        taken
    }
}

/// The process that draws the desktop (dwm.exe), unless it is just starting. When it begins anew, captures
/// from before go on without an error but never get another picture.
pub fn compositor() -> Option<u32> {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(FindWindowW(w!("Dwm"), None).ok()?, Some(&mut pid)) };
    (pid != 0).then_some(pid)
}

/// Counts up whenever Windows changed the screens or turned them on again. A capture from before can
/// go on without an error then and never get another picture.
pub static CHANGES: AtomicU32 = AtomicU32::new(0);

/// Whether the user is doing something, with the mouse on this screen.
pub fn used(rect: &RECT) -> bool {
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, ..Default::default() };
    let mut p = POINT::default();
    unsafe {
        let known = GetLastInputInfo(&mut last).as_bool() && GetCursorPos(&mut p).is_ok();
        known && GetTickCount().wrapping_sub(last.dwTime) < 1000 && PtInRect(rect, p).as_bool()
    }
}

/// Screens in hotkey order: the primary one first, then left to right.
pub fn screens() -> Vec<Screen> {
    unsafe extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        unsafe {
            let mut i = MONITORINFOEXW::default();
            i.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
            if GetMonitorInfoW(m, &mut i.monitorInfo).as_bool() {
                let _ = EnumDisplaySettingsW(PCWSTR(i.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode);
                (*(out.0 as *mut Vec<Screen>)).push(Screen {
                    monitor: m.0 as isize,
                    primary: i.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                    refresh: mode.dmDisplayFrequency.max(60),
                    rect: i.monitorInfo.rcMonitor,
                });
            }
        }
        true.into()
    }
    let mut list: Vec<Screen> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&mut list as *mut _ as isize));
    }
    list.sort_by_key(|s| (!s.primary, s.rect.left, s.rect.top));
    list
}
