use semver::Version;
use serde_json::{Value, json};
use std::{cmp::Ordering, time::Duration};

pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

pub fn check() -> Option<Value> {
    let repo = REPOSITORY
        .strip_prefix("https://github.com/")?
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let url = format!("https://raw.githubusercontent.com/{repo}/HEAD/Cargo.toml");
    let manifest = ureq::get(&url)
        .config()
        .timeout_global(Some(Duration::from_secs(6)))
        .https_only(true)
        .build()
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(256 * 1024)
        .read_to_string()
        .ok()?;
    compare(env!("CARGO_PKG_VERSION"), &manifest)
}

fn compare(current: &str, manifest: &str) -> Option<Value> {
    let manifest = manifest.parse::<toml::Table>().ok()?;
    let package = manifest.get("package")?;
    if package.get("name")?.as_str()? != env!("CARGO_PKG_NAME") {
        return None;
    }
    let latest = Version::parse(package.get("version")?.as_str()?).ok()?;
    Some(
        match Version::parse(current).ok()?.cmp_precedence(&latest) {
            Ordering::Less => {
                json!({"status":"available","version":latest.to_string(),"url":REPOSITORY})
            }
            Ordering::Equal => json!({"status":"current"}),
            Ordering::Greater => json!({"status":"prerelease"}),
        },
    )
}
