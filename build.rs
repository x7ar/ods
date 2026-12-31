//! Puts the icon, version and manifest into the program, and compiles its shaders. The installer uses this file too.
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    // Both packages find the assets from the folder this file is in.
    let package = PathBuf::from(var("CARGO_MANIFEST_DIR"));
    let installer = var("CARGO_PKG_NAME") == "installer";
    let assets = if installer { package.join("../assets") } else { package.join("assets") };
    println!("cargo:rerun-if-changed={}", assets.display());
    let out = Path::new(&var("OUT_DIR")).join("app.res");
    let version = var("CARGO_PKG_VERSION");
    let mut rc = Command::new(tool("rc.exe"));
    rc.arg("/nologo")
        .arg(format!("/dVERSION_NUMBERS={},0", version.replace('.', ",")))
        .arg(format!("/dVERSION_TEXT=\"{version}\""))
        .current_dir(&assets);
    if installer {
        rc.arg("/dINSTALLER");
    }
    let done = rc.arg("/fo").arg(&out).arg("app.rc").status().expect("rc.exe did not start");
    assert!(done.success(), "rc.exe failed");
    println!("cargo:rustc-link-arg-bins={}", out.display());
    if !installer {
        let shaders = [
            ("studio/figure", "vertex"),
            ("studio/figure", "pixel"),
            ("studio/model", "model_vertex"),
            ("studio/model", "model_pixel"),
            ("record/hdr", "hdr_vertex"),
            ("record/hdr", "hdr_pixel"),
        ];
        for (file, entry) in shaders {
            let source = package.join(format!("src/{file}.hlsl"));
            println!("cargo:rerun-if-changed={}", source.display());
            let target = if entry.ends_with("vertex") { "vs_5_0" } else { "ps_5_0" };
            let mut fxc = Command::new(tool("fxc.exe"));
            fxc.args(["/nologo", "/O3", "/T", target, "/E", entry, "/Fo"]).arg(out.with_file_name(entry)).arg(&source);
            assert!(fxc.status().expect("fxc.exe did not start").success(), "fxc.exe failed");
        }
    }
}

/// The newest version of a tool of the Windows SDK, which Rust's linker needs as well.
fn tool(name: &str) -> PathBuf {
    let kits = PathBuf::from(std::env::var("ProgramFiles(x86)").unwrap_or_default()).join("Windows Kits/10/bin");
    let found = std::fs::read_dir(&kits).into_iter().flatten().flatten().map(|e| e.path().join("x64").join(name));
    found.filter(|p| p.exists()).max().unwrap_or_else(|| panic!("no {name} in {}: install the Windows SDK", kits.display()))
}
