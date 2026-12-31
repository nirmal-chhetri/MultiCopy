use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits_bin) {
        let mut versions: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.join("x64").join("rc.exe").is_file())
            .collect();
        versions.sort();
        if let Some(latest) = versions.pop() {
            return Some(latest.join("x64").join("rc.exe"));
        }
    }
    Some(PathBuf::from("rc.exe"))
}

fn main() {
    println!("cargo:rerun-if-changed=assets/setup.rc");
    println!("cargo:rerun-if-changed=../assets/multicopy.ico");
    println!("cargo:rerun-if-changed=../target/release/multicopy.exe");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let res_path = out_dir.join("setup.res");
    let rc_path = Path::new("assets/setup.rc");

    let rc = find_rc_exe().expect("Could not locate Windows SDK rc.exe");
    let status = Command::new(&rc)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(rc_path)
        .status()
        .unwrap_or_else(|e| panic!("Failed to invoke rc.exe ({}): {e}", rc.display()));

    if !status.success() {
        panic!("rc.exe failed with status {status}");
    }

    println!(
        "cargo:rustc-link-arg-bin=multicopy-setup={}",
        res_path.display()
    );
}
