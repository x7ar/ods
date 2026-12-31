//! Starting with Windows, through a Task Scheduler entry for the current user. That needs an
//! administrator; for anyone else it is the plain list of programs Windows starts at logon.
use std::os::windows::process::CommandExt;
use std::process::Command;

const TASK: &str = "ODS autostart";
/// Its name up to 1.8.0.
const OLD: &str = "Recorder autostart";
const LIST: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn schtasks(args: &[&str]) -> Result<(), String> {
    run("schtasks", args)
}

fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let out = Command::new(program).args(args).creation_flags(CREATE_NO_WINDOW).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

pub fn set(on: bool) -> Result<(), String> {
    // Only one of the two may stay. Usually this one is not there, which is no failure.
    for name in [TASK, OLD] {
        let _ = run("reg", &["delete", LIST, "/v", name, "/f"]);
    }
    let _ = schtasks(&["/Delete", "/TN", OLD, "/F"]);
    if !on {
        // Already gone is what we want, so only a task that is still there counts as a failure.
        return schtasks(&["/Delete", "/TN", TASK, "/F"])
            .or_else(|e| if schtasks(&["/Query", "/TN", TASK]).is_ok() { Err(e) } else { Ok(()) });
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let env = |k| std::env::var(k).unwrap_or_default();
    let xml = task(&exe.to_string_lossy(), &format!("{}\\{}", env("USERDOMAIN"), env("USERNAME")));
    let file = std::env::temp_dir().join("ods-task.xml");
    let bytes: Vec<u8> = format!("\u{feff}{xml}").encode_utf16().flat_map(u16::to_le_bytes).collect();
    std::fs::write(&file, bytes).map_err(|e| e.to_string())?;
    let done = schtasks(&["/Create", "/TN", TASK, "/XML", &file.to_string_lossy(), "/F"]);
    let _ = std::fs::remove_file(&file);
    done.or_else(|_| run("reg", &["add", LIST, "/v", TASK, "/d", &format!("\"{}\" --background", exe.display()), "/f"]))
}

/// A plain `schtasks /SC ONLOGON` task would be stopped after 3 days and run at low priority.
fn task(exe: &str, user: &str) -> String {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let (exe, user) = (esc(exe), esc(user));
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Triggers><LogonTrigger><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--background</Arguments></Exec></Actions>
</Task>"#
    )
}
