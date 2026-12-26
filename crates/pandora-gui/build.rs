use std::path::Path;
use std::process::Command;

fn main() {
    // Re-run only when git HEAD changes (safe in source tarballs without .git)
    let git_head = Path::new("../../.git/HEAD");
    if git_head.exists() {
        println!("cargo:rerun-if-changed=../../.git/HEAD");
        if let Ok(head_txt) = std::fs::read_to_string(git_head) {
            if let Some(ref_rel) = head_txt.trim().strip_prefix("ref: ") {
                let ref_path = format!("../../.git/{ref_rel}");
                if Path::new(&ref_path).exists() {
                    println!("cargo:rerun-if-changed={ref_path}");
                }
            }
        }
    }

    let git_hash = Command::new("git")
        .args(["-c", "safe.directory=*", "rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "release".to_string());

    println!("cargo:rustc-env=CAL5700_GIT_HASH={git_hash}");

    embed_windows_icon();
}

fn embed_windows_icon() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }

    let manifest_dir = match std::env::var("CARGO_MANIFEST_DIR") {
        Ok(d) => std::path::PathBuf::from(d),
        Err(_) => return,
    };
    let ico_path = manifest_dir.join("../../assets/branding/color/icon.ico");
    println!("cargo:rerun-if-changed=../../assets/branding/color/icon.ico");
    if !ico_path.exists() {
        return;
    }

    let Some(rc_exe) = find_windows_rc_exe() else {
        return;
    };

    let out_dir = match std::env::var("OUT_DIR") {
        Ok(d) => std::path::PathBuf::from(d),
        Err(_) => return,
    };
    let rc_path = out_dir.join("pandora_icon.rc");
    let res_path = out_dir.join("pandora_icon.res");
    let escaped_ico = ico_path
        .canonicalize()
        .unwrap_or(ico_path)
        .to_string_lossy()
        .replace(r"\\?\", "")
        .replace('\\', "\\\\");
    if std::fs::write(&rc_path, format!("1 ICON \"{escaped_ico}\"\n")).is_err() {
        return;
    }

    let status = Command::new(rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status();
    if matches!(status, Ok(s) if s.success()) && res_path.exists() {
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    }
}

fn find_windows_rc_exe() -> Option<std::path::PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(std::path::PathBuf::from("rc.exe"));
    }
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH")
        .unwrap_or_default()
        .as_str()
    {
        "x86" => "x86",
        "aarch64" => "arm64",
        _ => "x64",
    };
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let entries = std::fs::read_dir(kits_bin).ok()?;
    let mut versions: Vec<std::path::PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    versions.sort();
    versions.reverse();
    for ver in versions {
        let candidate = ver.join(arch).join("rc.exe");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}
