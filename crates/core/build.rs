fn main() {
    // The frontend is embedded at compile time, so a new frontend build has
    // to trigger a rebuild of this crate.
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var_os("CARGO_FEATURE_EMBEDDED_FRONTEND").is_some() {
        println!("cargo:rerun-if-changed=../../web/build");
    }
}
