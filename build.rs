use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=crates/rubbyd/src");
    println!("cargo:rerun-if-changed=crates/rubbyd/Cargo.toml");
    println!("cargo:rerun-if-changed=crates/rubby-protocol/src");
    println!("cargo:rerun-if-changed=crates/rubby-protocol/Cargo.toml");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let profile_dir = profile_dir_from_out_dir(&out_dir);
    let exe_name = if cfg!(windows) {
        "rubbyd.exe"
    } else {
        "rubbyd"
    };
    let dest = profile_dir.join(exe_name);

    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let nested_target = out_dir.join("rubbyd-target");
    let mut command = Command::new(cargo);
    command
        .arg("build")
        .arg("-p")
        .arg("rubbyd")
        .arg("--manifest-path")
        .arg(manifest_dir.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &nested_target);
    if env::var("PROFILE").ok().as_deref() == Some("release") {
        command.arg("--release");
    }

    let status = command
        .status()
        .unwrap_or_else(|err| panic!("failed to build rubbyd: {err}"));
    if !status.success() {
        panic!("rubbyd build failed");
    }

    let profile = env::var("PROFILE").unwrap_or_else(|_| "debug".into());
    let built = nested_target.join(profile).join(exe_name);
    std::fs::copy(&built, &dest).unwrap_or_else(|err| {
        panic!(
            "failed to copy {} to {}: {err}",
            built.display(),
            dest.display()
        )
    });
}

fn profile_dir_from_out_dir(out_dir: &Path) -> PathBuf {
    out_dir
        .ancestors()
        .find(|path| path.file_name().and_then(|name| name.to_str()) == Some("build"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .expect("OUT_DIR should be inside target/<profile>/build/")
}
