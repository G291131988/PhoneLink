//! Injects the shared PhoneLink version into the PC binary.
//!
//! The single source of truth is the VERSION file in the project root, one
//! level above this crate. The phone app reads the same number (written into
//! AndroidManifest.xml and MainActivity.java by bump_version.py), so the two
//! sides can never drift apart.

use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is always set by cargo"),
    );
    let version_file = manifest_dir
        .parent()
        .expect("crate must live one level below the project root")
        .join("VERSION");

    // rebuild when the version file changes, not on every cargo invocation
    println!("cargo:rerun-if-changed={}", version_file.display());

    let raw = std::fs::read_to_string(&version_file).unwrap_or_else(|e| {
        panic!("cannot read {}: {}", version_file.display(), e)
    });
    let version = raw.trim();
    assert!(
        version.split('.').count() == 3,
        "VERSION must look like x.y.z, found {:?}",
        version
    );
    assert!(
        version.split('.').all(|p| p.parse::<u32>().is_ok()),
        "VERSION parts must be numbers, found {:?}",
        version
    );

    println!("cargo:rustc-env=PHONELINK_VERSION={}", version);
}
