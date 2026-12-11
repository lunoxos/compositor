use std::{env, path::PathBuf, process::Command};

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("Cargo should provide OUT_DIR"));
    let manifest_dir = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("Cargo should provide CARGO_MANIFEST_DIR"),
    );
    let schema_dir = manifest_dir.join("data");
    let status = Command::new("glib-compile-schemas")
        .arg("--strict")
        .arg(format!("--targetdir={}", out_dir.display()))
        .arg(&schema_dir)
        .status()
        .expect("glib-compile-schemas is required to build Lucompositor");

    if !status.success() {
        panic!("glib-compile-schemas failed to compile the GSettings schema");
    }

    println!("cargo:rerun-if-changed=data");
    println!("cargo:rustc-env=LUCOMPOSITOR_SCHEMA_DIR={}", out_dir.display());
}
