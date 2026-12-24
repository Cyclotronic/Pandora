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
}
