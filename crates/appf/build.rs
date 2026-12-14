use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=APPF_BUILD");
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let shown = match env::var("APPF_BUILD") {
        Ok(build) if !build.is_empty() => format!("{version} ({build})"),
        _ => version,
    };
    println!("cargo:rustc-env=APPF_VERSION={shown}");
}
