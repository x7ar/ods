//! Flashes the primary screen white and beeps at the same moment, once a second,
//! to measure how far apart picture and sound land in a recording.
//! Usage: sync_test <seconds>
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Diagnostics::Debug::Beep;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

fn main() -> Result<()> {
    let secs: u64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(6);
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            None,
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            600,
            600,
            None,
            None,
            None,
            None,
        )?;
        let dc = GetDC(Some(hwnd));
        let fill = |c| {
            let b = CreateSolidBrush(COLORREF(c));
            FillRect(dc, &RECT { left: 0, top: 0, right: 600, bottom: 600 }, b);
            let _ = DeleteObject(b.into());
            let _ = GdiFlush();
        };
        let start = Instant::now();
        for i in 1..=secs {
            fill(0);
            std::thread::sleep((start + Duration::from_secs(i)).saturating_duration_since(Instant::now()));
            fill(0xFFFFFF);
            let _ = DwmFlush();
            let _ = Beep(1000, 150);
        }
    }
    Ok(())
}
