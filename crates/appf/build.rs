use std::env;

fn main() {
    println!("cargo:rerun-if-env-changed=APPF_COMMIT");
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let shown = match env::var("APPF_COMMIT") {
        Ok(commit) if !commit.is_empty() => format!("{version} ({commit})"),
        _ => version,
    };
    println!("cargo:rustc-env=APPF_VERSION={shown}");
}
