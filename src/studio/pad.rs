//! What is pressed on a game controller, also while a game has the keyboard. Xbox controllers and all
//! that act like one are asked through XInput, PlayStation's through what they send by themselves.
// shortcut: other controllers are not seen unless Steam or a driver makes them look like Xbox ones;
// read their buttons with HidP_GetUsages if somebody has one.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::XboxController::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Windows has numbers for these buttons among its keys, though no key ever sends them.
pub const CODES: std::ops::RangeInclusive<u16> = VK_GAMEPAD_A.0..=VK_GAMEPAD_RIGHT_THUMBSTICK_BUTTON.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    /// One bit for each of `CODES`.
    held: u16,
    /// Left stick, right stick (to the right and up, from -1 to 1), and both triggers from 0 to 1.
    pub axes: [f32; 6],
}

impl Pad {
    pub fn down(&self, code: u16) -> bool {
        CODES.contains(&code) && self.held >> (code - CODES.start()) & 1 != 0
    }

    fn new(held: &[(bool, VIRTUAL_KEY)], sticks: [f32; 4], triggers: [f32; 2]) -> Pad {
        let held = held.iter().filter(|h| h.0).fold(0, |all, h| all | 1 << (h.1.0 - CODES.start()));
        let mut axes = [0.0; 6];
        for (i, s) in sticks.chunks(2).enumerate() {
            // Sticks never rest exactly in the middle. Steps this small cannot be seen.
            if s[0].hypot(s[1]) > 0.1 {
                axes[i * 2..][..2].copy_from_slice(&[0, 1].map(|k| (s[k].clamp(-1.0, 1.0) * 50.0).round() / 50.0));
            }
        }
        axes[4..].copy_from_slice(&triggers.map(|t| (t * 50.0).round() / 50.0));
        Pad { held, axes }
    }

    fn busy(&self) -> bool {
        self.held != 0 || self.axes.iter().any(|a| a.abs() > 0.3)
    }
}

/// How long nobody has to ask before the reading stops.
const REST: Duration = Duration::from_secs(5);

struct State {
    running: bool,
    asked: Option<Instant>,
    /// Nothing while no controller is connected.
    pad: Option<Pad>,
}

static STATE: Mutex<State> = Mutex::new(State { running: false, asked: None, pad: None });

/// The controller that was used last, as it is now. The first question starts the reading.
pub fn now() -> Option<Pad> {
    let mut s = STATE.lock().unwrap();
    s.asked = Some(Instant::now());
    if !std::mem::replace(&mut s.running, true) {
        std::thread::spawn(|| {
            if let Err(e) = run() {
                crate::log(&format!("controller: {e}"));
                // Not again at every picture.
                std::thread::sleep(REST);
                STATE.lock().unwrap().running = false;
            }
        });
    }
    s.pad
}

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Xbox(u32),
    Raw(isize),
}

fn run() -> Result<()> {
    let window = unsafe {
        CreateWindowExW(Default::default(), w!("Static"), None, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None)?
    };
    // Joysticks and controllers, also while another program is in front.
    let kind = |usage, flags, to| RAWINPUTDEVICE { usUsagePage: 1, usUsage: usage, dwFlags: flags, hwndTarget: to };
    let size = size_of::<RAWINPUTDEVICE>() as u32;
    let listen = unsafe { RegisterRawInputDevices(&[4, 5].map(|u| kind(u, RIDEV_INPUTSINK | RIDEV_DEVNOTIFY, window)), size) };
    let mut known: HashMap<isize, (u32, u32)> = HashMap::new();
    let mut used: Option<Source> = None;
    let mut xbox = [false; 4];
    let mut look = Instant::now();
    while listen.is_ok() {
        std::thread::sleep(Duration::from_millis(5));
        let mut news: Vec<(Source, Option<Pad>)> = vec![];
        let mut m = MSG::default();
        while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
            match m.message {
                WM_INPUT => {
                    if let Some((device, report)) = read(HRAWINPUT(m.lParam.0 as _)) {
                        let id = *known.entry(device).or_insert_with(|| maker(device));
                        news.extend(sony(id, &report).map(|p| (Source::Raw(device), Some(p))));
                    }
                }
                WM_INPUT_DEVICE_CHANGE if m.wParam.0 as u32 == GIDC_REMOVAL => {
                    known.remove(&m.lParam.0);
                    news.push((Source::Raw(m.lParam.0), None));
                }
                _ => {}
            }
            unsafe { DispatchMessageW(&m) };
        }
        // Asking for one that is not there takes long.
        let all = look <= Instant::now();
        if all {
            look = Instant::now() + Duration::from_secs(2);
        }
        for (i, is) in xbox.iter_mut().enumerate().filter(|x| all || *x.1) {
            let mut s = XINPUT_STATE::default();
            let there = unsafe { XInputGetState(i as u32, &mut s) } == 0;
            if there || *is {
                news.push((Source::Xbox(i as u32), there.then(|| xinput(&s.Gamepad))));
            }
            *is = there;
        }
        let mut state = STATE.lock().unwrap();
        for (from, pad) in news {
            if pad.is_some_and(|p| used.is_none() || p.busy()) {
                used = Some(from);
            }
            if used == Some(from) {
                state.pad = pad;
                used = used.filter(|_| pad.is_some());
            }
        }
        if state.asked.is_none_or(|t| t.elapsed() > REST) {
            // Under the same lock as the question that would start it again.
            (state.running, state.pad) = (false, None);
            break;
        }
    }
    unsafe {
        // Only if nobody has begun anew by now, whose window it would be.
        let state = STATE.lock().unwrap();
        if !state.running || listen.is_err() {
            let _ = RegisterRawInputDevices(&[4, 5].map(|u| kind(u, RIDEV_REMOVE, Default::default())), size);
        }
        drop(state);
        let _ = DestroyWindow(window);
    }
    listen
}

fn xinput(g: &XINPUT_GAMEPAD) -> Pad {
    let on = |b| g.wButtons.contains(b);
    let held = [
        (on(XINPUT_GAMEPAD_A), VK_GAMEPAD_A),
        (on(XINPUT_GAMEPAD_B), VK_GAMEPAD_B),
        (on(XINPUT_GAMEPAD_X), VK_GAMEPAD_X),
        (on(XINPUT_GAMEPAD_Y), VK_GAMEPAD_Y),
        (on(XINPUT_GAMEPAD_LEFT_SHOULDER), VK_GAMEPAD_LEFT_SHOULDER),
        (on(XINPUT_GAMEPAD_RIGHT_SHOULDER), VK_GAMEPAD_RIGHT_SHOULDER),
        (on(XINPUT_GAMEPAD_BACK), VK_GAMEPAD_VIEW),
        (on(XINPUT_GAMEPAD_START), VK_GAMEPAD_MENU),
        (on(XINPUT_GAMEPAD_LEFT_THUMB), VK_GAMEPAD_LEFT_THUMBSTICK_BUTTON),
        (on(XINPUT_GAMEPAD_RIGHT_THUMB), VK_GAMEPAD_RIGHT_THUMBSTICK_BUTTON),
        (on(XINPUT_GAMEPAD_DPAD_UP), VK_GAMEPAD_DPAD_UP),
        (on(XINPUT_GAMEPAD_DPAD_DOWN), VK_GAMEPAD_DPAD_DOWN),
        (on(XINPUT_GAMEPAD_DPAD_LEFT), VK_GAMEPAD_DPAD_LEFT),
        (on(XINPUT_GAMEPAD_DPAD_RIGHT), VK_GAMEPAD_DPAD_RIGHT),
    ];
    let sticks = [g.sThumbLX, g.sThumbLY, g.sThumbRX, g.sThumbRY].map(|v| v as f32 / 32767.0);
    Pad::new(&held, sticks, [g.bLeftTrigger, g.bRightTrigger].map(|v| v as f32 / 255.0))
}

/// One report of a DualShock 4 or a DualSense, through its cable or Bluetooth.
fn sony((vendor, product): (u32, u32), b: &[u8]) -> Option<Pad> {
    let newer = matches!(product, 0x0ce6 | 0x0df2);
    // Where the sticks begin, and whether the triggers come before the buttons. Over Bluetooth both
    // begin with the older, short report, until a game asks for the long one.
    let (at, newer) = match (*b.first()?, newer) {
        _ if vendor != 0x054c => return None,
        (0x31, true) => (2, true),
        (0x01, true) if b.len() == 64 => (1, true),
        (0x11, false) => (3, false),
        (0x01, _) => (1, false),
        _ => return None,
    };
    let b = b.get(at..at + 11)?;
    let (first, second, triggers) = if newer { (b[7], b[8], [b[4], b[5]]) } else { (b[4], b[5], [b[7], b[8]]) };
    // The cross counts from the top, clockwise in eighths; 8 is not pressed.
    let cross = first & 15;
    let bit = |b: u8, i: u8| b >> i & 1 != 0;
    let held = [
        (bit(first, 5), VK_GAMEPAD_A),
        (bit(first, 6), VK_GAMEPAD_B),
        (bit(first, 4), VK_GAMEPAD_X),
        (bit(first, 7), VK_GAMEPAD_Y),
        (bit(second, 0), VK_GAMEPAD_LEFT_SHOULDER),
        (bit(second, 1), VK_GAMEPAD_RIGHT_SHOULDER),
        (bit(second, 4), VK_GAMEPAD_VIEW),
        (bit(second, 5), VK_GAMEPAD_MENU),
        (bit(second, 6), VK_GAMEPAD_LEFT_THUMBSTICK_BUTTON),
        (bit(second, 7), VK_GAMEPAD_RIGHT_THUMBSTICK_BUTTON),
        (matches!(cross, 7 | 0 | 1), VK_GAMEPAD_DPAD_UP),
        (matches!(cross, 1..=3), VK_GAMEPAD_DPAD_RIGHT),
        (matches!(cross, 3..=5), VK_GAMEPAD_DPAD_DOWN),
        (matches!(cross, 5..=7), VK_GAMEPAD_DPAD_LEFT),
    ];
    let part = |v: u8| (v as f32 - 128.0) / 127.0;
    let sticks = [part(b[0]), -part(b[1]), part(b[2]), -part(b[3])];
    Some(Pad::new(&held, sticks, triggers.map(|v| v as f32 / 255.0)))
}

/// Who made a device, and which one it is.
fn maker(device: isize) -> (u32, u32) {
    let mut size = size_of::<RID_DEVICE_INFO>() as u32;
    let mut info = RID_DEVICE_INFO { cbSize: size, ..Default::default() };
    unsafe {
        let n = GetRawInputDeviceInfoW(Some(HANDLE(device as _)), RIDI_DEVICEINFO, Some(&mut info as *mut _ as _), &mut size);
        let known = n != u32::MAX && n > 0 && info.dwType == RIM_TYPEHID;
        if known { (info.Anonymous.hid.dwVendorId, info.Anonymous.hid.dwProductId) } else { (0, 0) }
    }
}

/// The device and its newest report.
fn read(input: HRAWINPUT) -> Option<(isize, Vec<u8>)> {
    let head = size_of::<RAWINPUTHEADER>();
    // For the alignment that the header needs.
    let mut data = [0u64; 512];
    let mut size = size_of_val(&data) as u32;
    let n = unsafe { GetRawInputData(input, RID_INPUT, Some(data.as_mut_ptr() as _), &mut size, head as u32) };
    if n == u32::MAX || (n as usize) < head + 8 {
        return None;
    }
    let (header, bytes) =
        unsafe { (&*(data.as_ptr() as *const RAWINPUTHEADER), std::slice::from_raw_parts(data.as_ptr() as *const u8, n as usize)) };
    if header.dwType != RIM_TYPEHID.0 {
        return None;
    }
    let number = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize;
    let (each, count) = (number(head), number(head + 4));
    let last = head + 8 + each.checked_mul(count.checked_sub(1)?)?;
    Some((header.hDevice.0 as isize, bytes.get(last..last + each)?.to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_become_buttons() {
        let all = |p: Pad| CODES.filter(|c| p.down(*c)).map(VIRTUAL_KEY).collect::<Vec<_>>();
        // Left stick right and up, cross and up-right, L1 and options, the left trigger half.
        let old = [255, 1, 128, 130, 0x21, 0x21, 0, 128, 0, 0, 0];
        let new = [255, 1, 128, 130, 128, 0, 9, 0x21, 0x21, 0, 0];
        let cable = |b: &[u8]| [&[1][..], b, &[0; 52]].concat();
        let want = [VK_GAMEPAD_A, VK_GAMEPAD_LEFT_SHOULDER, VK_GAMEPAD_DPAD_UP, VK_GAMEPAD_DPAD_RIGHT, VK_GAMEPAD_MENU];
        for (id, report) in [
            (0x09cc, cable(&old)),
            (0x09cc, [&[0x11, 0xc0, 0][..], &old, &[0; 60]].concat()),
            (0x0ce6, cable(&new)),
            (0x0ce6, [&[0x31, 0][..], &new, &[0; 60]].concat()),
            (0x0ce6, [&[1][..], &old, &[0; 60]].concat()),
        ] {
            let p = sony((0x054c, id), &report).unwrap();
            assert_eq!((all(p), p.axes), (want.to_vec(), [1.0, 1.0, 0.0, 0.0, 0.5, 0.0]));
        }
        assert!(sony((0x046d, 0x09cc), &cable(&old)).is_none() && sony((0x054c, 0x09cc), &[1, 2]).is_none());
        let rest = sony((0x054c, 0x09cc), &cable(&[125, 131, 128, 128, 8, 0, 0, 0, 0, 0, 0])).unwrap();
        assert!(rest == Pad::default() && !rest.busy());
        let g =
            XINPUT_GAMEPAD { wButtons: XINPUT_GAMEPAD_Y | XINPUT_GAMEPAD_BACK, sThumbRY: -32768, bRightTrigger: 255, ..Default::default() };
        let p = xinput(&g);
        assert_eq!((all(p), p.axes), (vec![VK_GAMEPAD_Y, VK_GAMEPAD_VIEW], [0.0, 0.0, 0.0, -1.0, 0.0, 1.0]));
    }

    /// Needs a controller: says what it does for ten seconds.
    #[test]
    #[ignore]
    fn listen() {
        for _ in 0..40 {
            println!("{:?}", now());
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}
