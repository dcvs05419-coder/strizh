//! Tells the linker where `libtdjson.so` lives.
//!
//! `TDJSON_LIB_DIR` is a directory with one subdirectory per Android ABI,
//! for example `<dir>/arm64-v8a/libtdjson.so`. A flat directory that contains
//! the library itself is accepted too (host-side tests).

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo::rerun-if-env-changed=TDJSON_LIB_DIR");
    println!("cargo::rustc-link-lib=dylib=tdjson");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let Some(root) = env::var_os("TDJSON_LIB_DIR").map(PathBuf::from) else {
        if target_os == "android" {
            println!("cargo::error=TDJSON_LIB_DIR is not set, see README.md");
        }
        return;
    };

    let abi = match env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64-v8a",
        Ok("arm") => "armeabi-v7a",
        Ok("x86_64") => "x86_64",
        Ok("x86") => "x86",
        _ => "",
    };
    let per_abi = root.join(abi);
    let dir = if !abi.is_empty() && per_abi.is_dir() {
        per_abi
    } else {
        root
    };
    println!("cargo::rustc-link-search=native={}", dir.display());
}
