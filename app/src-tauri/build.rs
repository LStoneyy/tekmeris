fn main() {
    ensure_external_bin_placeholders();
    tauri_build::build()
}

/// `tauri_build::build()` copies the `bundle.externalBin` sidecars
/// (`binaries/tectonic-<target-triple>`, `binaries/officecli-<target-triple>`,
/// see `tauri.conf.json`) on *every* build of this crate, not just when
/// actually bundling, and fails hard if they are missing. The real
/// binaries come from `scripts/fetch-tools.sh`, which developers and CI
/// normally never run for a plain `cargo build`/`test`/`clippy`. So for
/// any profile other than `release`, create empty placeholder files for
/// the current target triple when they are absent, with a `cargo:warning`
/// pointing at the script. A `release` build never gets a placeholder,
/// so a release bundle can't silently ship a non-functional empty binary.
fn ensure_external_bin_placeholders() {
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        return;
    }

    let Ok(target) = std::env::var("TARGET") else {
        return;
    };
    let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") else {
        return;
    };

    let binaries_dir = std::path::Path::new(&manifest_dir).join("binaries");
    if let Err(err) = std::fs::create_dir_all(&binaries_dir) {
        println!(
            "cargo:warning=could not create {}: {err}",
            binaries_dir.display()
        );
        return;
    }

    for name in ["tectonic", "officecli"] {
        let path = binaries_dir.join(format!("{name}-{target}"));
        if path.exists() {
            continue;
        }
        if let Err(err) = std::fs::write(&path, []) {
            println!(
                "cargo:warning=could not create placeholder {}: {err}",
                path.display()
            );
            continue;
        }
        println!(
            "cargo:warning=created empty placeholder {}; run scripts/fetch-tools.sh for a real external binary before `tauri build`",
            path.display()
        );
    }
}
