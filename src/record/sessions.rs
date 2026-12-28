//! Which programs make sound, and which of them have to be recorded to get each sound exactly once.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::*;

/// (process, parent process, name) of everything that runs.
pub type Processes = Vec<(u32, u32, String)>;

/// Hears from Windows that a program is about to play something.
#[implement(IAudioSessionNotification)]
struct Bell(Arc<AtomicBool>);

impl IAudioSessionNotification_Impl for Bell_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> Result<()> {
        self.0.store(true, Relaxed);
        Ok(())
    }
}

struct Output {
    id: String,
    manager: IAudioSessionManager2,
    bell: Option<IAudioSessionNotification>,
}

impl Drop for Output {
    fn drop(&mut self) {
        if let Some(b) = &self.bell {
            let _ = unsafe { self.manager.UnregisterSessionNotification(b) };
        }
    }
}

/// Everything that plays, on every output of the computer.
pub struct Sessions {
    devices: IMMDeviceEnumerator,
    outputs: Vec<Output>,
    /// Becomes true when a program starts to play; only if it was asked for.
    ring: Option<Arc<AtomicBool>>,
}

impl Sessions {
    /// Only a thread that belongs to the multithreaded apartment may ask for the `ring`.
    pub fn new(ring: Option<Arc<AtomicBool>>) -> Result<Sessions> {
        Ok(Sessions { devices: unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? }, outputs: vec![], ring })
    }

    /// Follows outputs that were plugged in or out.
    fn follow(&mut self) -> Result<()> {
        unsafe {
            let all = self.devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let mut there = Vec::new();
            for i in 0..all.GetCount()? {
                let device = all.Item(i)?;
                let id = device.GetId()?;
                let text = id.to_string();
                CoTaskMemFree(Some(id.0 as _));
                there.push((text?, device));
            }
            self.outputs.retain(|o| there.iter().any(|t| t.0 == o.id));
            for (id, device) in there {
                if self.outputs.iter().any(|o| o.id == id) {
                    continue;
                }
                let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                let bell = self.ring.clone().map(|r| Bell(r).into());
                if let Some(b) = &bell {
                    manager.RegisterSessionNotification(b)?;
                }
                self.outputs.push(Output { id, manager, bell });
            }
        }
        Ok(())
    }

    /// (process, its sound) for each program that plays or could go on playing at any moment.
    pub fn list(&mut self) -> Vec<(u32, IAudioSessionControl2)> {
        if let Err(e) = self.follow() {
            crate::log(&format!("sound outputs: {e}"));
        }
        let mut list = Vec::new();
        for o in &self.outputs {
            let mut read = || -> Result<()> {
                unsafe {
                    // Windows only announces new sessions to those who have asked for the old ones.
                    let all = o.manager.GetSessionEnumerator()?;
                    for i in 0..all.GetCount()? {
                        let s: IAudioSessionControl2 = all.GetSession(i)?.cast()?;
                        // shortcut: Windows' own dings belong to no process and are left out.
                        if let Ok(pid) = s.GetProcessId()
                            && pid != 0
                            && s.GetState()? != AudioSessionStateExpired
                        {
                            list.push((pid, s));
                        }
                    }
                }
                Ok(())
            };
            let _ = read();
        }
        list
    }
}

/// When a process started. Numbers are used again, so a "parent" can be younger than its child.
fn started(pid: u32) -> u64 {
    let mut t = [FILETIME::default(); 4];
    let [a, b, c, d] = &mut t;
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return 0 };
        let _ = GetProcessTimes(p, a, b, c, d);
        let _ = CloseHandle(p);
    }
    (t[0].dwHighDateTime as u64) << 32 | t[0].dwLowDateTime as u64
}

pub fn parent(all: &Processes, pid: u32) -> Option<u32> {
    let up = all.iter().find(|p| p.0 == pid)?.1;
    (up != 0 && all.iter().any(|p| p.0 == up) && started(up) <= started(pid)).then_some(up)
}

/// Windows records a process together with all that it has started. So that nothing is heard twice,
/// this leaves out whatever another one brings along, and whatever would bring something along that
/// belongs elsewhere: a launcher, for example, loses against the game it started.
///
/// `apps` are (process, its group; none if it is not to be recorded).
pub fn choose(apps: &[(u32, Option<usize>)], parent: impl Fn(u32) -> Option<u32>) -> Vec<(u32, usize)> {
    let above: Vec<Vec<u32>> = apps.iter().map(|a| std::iter::successors(parent(a.0), |p| parent(*p)).take(32).collect()).collect();
    let mixed = |pid: u32, group: Option<usize>| apps.iter().zip(&above).any(|(a, up)| a.1 != group && up.contains(&pid));
    let mut list: Vec<(u32, usize)> = Vec::new();
    for ((pid, group), up) in apps.iter().zip(&above) {
        let Some(g) = *group else { continue };
        let covered = apps.iter().any(|a| a.1.is_some() && up.contains(&a.0) && !mixed(a.0, a.1));
        if !mixed(*pid, *group) && !covered && !list.contains(&(*pid, g)) {
            list.push((*pid, g));
        }
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_exactly_once() {
        // 1 launcher > 2 game > 3 its helper;  5 browser;  6 mixer.
        let up = |pid| match pid {
            2 => Some(1),
            3 => Some(2),
            _ => None,
        };
        let c = |apps: &[(u32, Option<usize>)]| choose(apps, up);
        assert_eq!(c(&[(5, Some(1)), (5, Some(1)), (6, None)]), [(5, 1)]);
        // The launcher brings along the game, and the game its helper.
        assert_eq!(c(&[(1, Some(0)), (2, Some(0)), (3, Some(0))]), [(1, 0)]);
        // In different groups the launcher has to go, or the game would be in both.
        assert_eq!(c(&[(1, Some(2)), (2, Some(0)), (3, Some(0))]), [(2, 0)]);
        assert_eq!(c(&[(1, Some(0)), (3, None)]), []);
        assert_eq!(c(&[(1, None), (3, Some(1))]), [(3, 1)]);
    }
}
