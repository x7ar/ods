//! The connected screens.
use crate::log;
use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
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
