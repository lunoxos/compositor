use std::{env, process::Command};

fn main() {
    let out_dir = env::var("OUT_DIR").expect("Cargo should provide OUT_DIR");
    let manifest_dir =
        env::var("CARGO_MANIFEST_DIR").expect("Cargo should provide CARGO_MANIFEST_DIR");
    let schema_dir = std::path::Path::new(&manifest_dir).join("data");
    let status = Command::new("glib-compile-schemas")
        .arg("--strict")
        .arg(format!("--targetdir={out_dir}"))
        .arg(schema_dir)
        .status()
        .expect("glib-compile-schemas is required to build Lucompositor");

    if !status.success() {
        panic!("glib-compile-schemas failed to compile the GSettings schema");
    }

    println!("cargo:rerun-if-changed=data/org.lunox.compositor.gschema.xml");
    println!("cargo:rustc-env=LUCOMPOSITOR_SCHEMA_DIR={out_dir}");
}
