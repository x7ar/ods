#![windows_subsystem = "windows"]
//! The installer, which is also the remover it leaves behind.
//!
//! RecorderSetup.exe [--silent] [--dir <program folder>] [--clips <recordings folder>] [--no-desktop] [--no-autostart] [--launch]
//! uninstall.exe --uninstall [--silent]
//! installer.exe --pack <new installer> <file>...       (used by build.cmd)
#[path = "../../src/ui/gfx.rs"]
#[allow(dead_code)]
mod gfx;
#[macro_use]
#[path = "../../src/lang.rs"]
mod lang;
mod pack;
mod steps;
mod window;

use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    if has("--pack") {
        let files: Vec<&Path> = args[2..].iter().map(Path::new).collect();
        let stub = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        return pack::build(Path::new(&args[1]), &stub, &files).unwrap();
    }
    let remove = has("--uninstall");
    let mut plan = steps::Plan::new();
    if let Some(d) = value("--dir") {
        plan.program = d.into();
    }
    if let Some(c) = value("--clips") {
        plan.clips = c.into();
    }
    plan.desktop = !has("--no-desktop");
    plan.autostart &= !has("--no-autostart");
    lang::set(plan.english);
    if has("--silent") {
        let done = if remove { steps::uninstall() } else { steps::install(&plan, |_| {}) };
        if has("--launch") {
            // Also after a failure: the old version may have been closed by then.
            steps::launch(&plan.program);
        }
        if let Err(e) = &done {
            // Seen when the caller collects the output.
            eprintln!("{e}");
        } else if remove {
            steps::vanish();
        }
        std::process::exit(done.is_err() as i32);
    }
    if let Err(e) = window::run(plan, remove) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
