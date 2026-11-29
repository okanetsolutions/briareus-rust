//! Compiles res/briareus.rc (icon, manifest, dialogs, version) with the Windows SDK's rc.exe and links the .res into
//! Briareus.exe. Without an SDK the build goes on with a warning and the executable has no resources.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=res");
    println!("cargo:rerun-if-env-changed=RC");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        println!("cargo:warning=Skipping res/briareus.rc: resources are compiled only for the MSVC Windows target.");
        return;
    }
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("x86_64") => "x64",
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };
    let Some((rc, sdk_include)) = find_rc(arch) else {
        println!("cargo:warning=rc.exe was not found (set RC or install the Windows SDK); Briareus.exe is built without its icon and manifest.");
        return;
    };
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let res_dir = manifest_dir.join("res");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("briareus.res");
    let mut cmd = Command::new(&rc);
    cmd.arg("/nologo").arg("/I").arg(&res_dir);
    for dir in sdk_include {
        cmd.arg("/I").arg(dir);
    }
    cmd.arg("/fo").arg(&out).arg(res_dir.join("briareus.rc"));
    match cmd.status() {
        Ok(status) if status.success() => {
            // link.exe takes a compiled resource file like an object file.
            println!("cargo:rustc-link-arg-bins={}", out.display());
        }
        Ok(status) => println!("cargo:warning=rc.exe failed ({status}); Briareus.exe is built without resources."),
        Err(e) => println!("cargo:warning=rc.exe could not run ({e}); Briareus.exe is built without resources."),
    }
}

/// rc.exe and the SDK include directories it needs for <windows.h> and <commctrl.h>. A Developer Command Prompt sets
/// INCLUDE itself; otherwise the newest Windows 10/11 SDK is used.
fn find_rc(arch: &str) -> Option<(PathBuf, Vec<PathBuf>)> {
    let kits = env::var_os("WindowsSdkDir")
        .map(PathBuf::from)
        .or_else(|| env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join("Windows Kits").join("10")))
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10"));
    let version = newest_version(&kits.join("Include"));
    let mut include = Vec::new();
    if env::var_os("INCLUDE").is_none()
        && let Some(v) = &version
    {
        for sub in ["um", "shared", "ucrt", "winrt"] {
            let dir = kits.join("Include").join(v).join(sub);
            if dir.is_dir() {
                include.push(dir);
            }
        }
    }
    if let Some(rc) = env::var_os("RC").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some((rc, include));
    }
    if let Some(v) = &version {
        let rc = kits.join("bin").join(v).join(arch).join("rc.exe");
        if rc.is_file() {
            return Some((rc, include));
        }
        // An x64 rc.exe compiles resources for any target.
        let rc = kits.join("bin").join(v).join("x64").join("rc.exe");
        if rc.is_file() {
            return Some((rc, include));
        }
    }
    let on_path = env::var_os("PATH")
        .into_iter()
        .flat_map(|p| env::split_paths(&p).collect::<Vec<_>>())
        .map(|d| d.join("rc.exe"))
        .find(|p| p.is_file())?;
    Some((on_path, include))
}

fn newest_version(include_root: &Path) -> Option<String> {
    let mut versions: Vec<(Vec<u32>, String)> = std::fs::read_dir(include_root)
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let key: Vec<u32> = name.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
            e.path().join("um").join("windows.h").is_file().then_some((key, name))
        })
        .collect();
    versions.sort();
    versions.pop().map(|(_, name)| name)
}
