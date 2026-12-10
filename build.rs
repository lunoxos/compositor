use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("Cargo should provide OUT_DIR"));
    let manifest_dir = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("Cargo should provide CARGO_MANIFEST_DIR"),
    );
    compile_schemas(&manifest_dir, &out_dir);
    build_session_payload(&manifest_dir, &out_dir);
}

fn compile_schemas(manifest_dir: &Path, out_dir: &Path) {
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

fn build_session_payload(manifest_dir: &Path, out_dir: &Path) {
    let session_dir = manifest_dir.join("session");
    let payload = out_dir.join("session");
    if let Err(error) = fs::create_dir_all(&payload) {
        panic!("failed to create the session payload directory: {error}");
    }

    for file in ["lunox-session", "lunox.desktop"] {
        if let Err(error) = fs::copy(session_dir.join(file), payload.join(file)) {
            panic!("failed to copy {file} into the session payload: {error}");
        }
    }

    let template = fs::read_to_string(session_dir.join("session.env.in"))
        .expect("failed to read session/session.env.in");
    let dev_root = manifest_dir
        .parent()
        .unwrap_or(manifest_dir)
        .to_string_lossy()
        .into_owned();
    let template = template.replace("@DEV_ROOT@", &dev_root);
    if let Err(error) = fs::write(payload.join("session.env"), template) {
        panic!("failed to write session.env into the session payload: {error}");
    }

    println!("cargo:rerun-if-changed=session");
    println!("cargo:rustc-env=LUCOMPOSITOR_SESSION_DIR={}", payload.display());
}
