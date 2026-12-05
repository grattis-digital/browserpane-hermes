//! Generates every Xorg, glamor, DRI3, Present, RandR, Damage, DRM, GBM, EGL and
//! libc layout or constant the module touches from the headers installed in the
//! build image. Nothing is transcribed by hand; see `bindings/` for the lists.

#[path = "bindings/header.rs"]
mod header;
#[path = "bindings/items.rs"]
mod items;

use std::{env, path::PathBuf, process::Command};

/// The module must keep the lazy function binding of an ordinary Xorg driver:
/// `fb` is loaded by `PreInit`, after Xorg has already `dlopen`ed this module.
const LINK_MODEL: &str = "relro-level=partial";

fn pkg_config(query: &str, modules: &[&str]) -> Vec<String> {
    let output = Command::new("pkg-config")
        .arg(query)
        .args(modules)
        .output()
        .expect("pkg-config must be installed in the build image");
    assert!(
        output.status.success(),
        "pkg-config failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("pkg-config output is UTF-8")
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

fn require_link_model() {
    let flags = env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    assert!(
        flags.split('\x1f').any(|flag| flag.ends_with(LINK_MODEL)),
        "build from native/gpu-dummy/driver (its .cargo/config.toml) or pass \
         RUSTFLAGS='-C {LINK_MODEL}': Xorg loads `fb` after this module"
    );
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=bindings/header.rs");
    println!("cargo::rerun-if-changed=bindings/items.rs");
    println!("cargo::rerun-if-env-changed=CARGO_ENCODED_RUSTFLAGS");
    require_link_model();

    // `-fvisibility=hidden` only affects code generation for definitions; given to
    // libclang it would merely hide declarations from bindgen. Defines are kept.
    let cflags = pkg_config("--cflags", &header::CFLAGS_MODULES)
        .into_iter()
        .filter(|flag| flag != "-fvisibility=hidden");
    let mut builder = bindgen::Builder::default()
        .header_contents("bpane-xorg-sdk.h", header::CONTENTS)
        .clang_args(header::CLANG_ARGS)
        .clang_args(cflags)
        .use_core()
        .ctypes_prefix("core::ffi")
        .rust_edition(bindgen::RustEdition::Edition2024)
        .wrap_unsafe_ops(true)
        .generate_cstr(true)
        .prepend_enum_name(false)
        .layout_tests(true)
        .derive_default(true)
        .generate_comments(false)
        .formatter(bindgen::Formatter::Rustfmt);
    for name in items::FUNCTIONS {
        builder = builder.allowlist_function(name);
    }
    for name in items::VARIABLES {
        builder = builder.allowlist_var(name);
    }
    for name in items::TYPES {
        builder = builder.allowlist_type(name);
    }
    let bindings = builder
        .generate()
        .expect("bindgen must parse the installed Xorg SDK headers");
    let text = bindings.to_string();
    items::require_generated(&text);
    let output = PathBuf::from(env::var("OUT_DIR").expect("Cargo supplies OUT_DIR"));
    std::fs::write(output.join("xorg.rs"), text).expect("write generated bindings");

    for flag in pkg_config("--libs", &header::LIBS_MODULES) {
        if let Some(name) = flag.strip_prefix("-l") {
            println!("cargo::rustc-link-lib={name}");
        } else if let Some(path) = flag.strip_prefix("-L") {
            println!("cargo::rustc-link-search=native={path}");
        }
    }
}
