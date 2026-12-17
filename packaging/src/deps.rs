use anyhow::{Context, Result, ensure};
use std::{collections::BTreeSet, path::PathBuf};
use xshell::{Shell, cmd};

const LOCK: &str = "packaging/commkit.lock";

fn crates(sh: &Shell) -> Result<BTreeSet<String>> {
    let lock = sh.read_file("Cargo.lock")?.parse::<toml::Table>()?;
    let packages = lock["package"]
        .as_array()
        .context("Missing Cargo.lock packages")?;
    Ok(packages
        .iter()
        .filter_map(|p| p["name"].as_str())
        .filter(|name| *name == "commkit" || name.starts_with("commkit-"))
        .map(String::from)
        .collect())
}

pub fn update(sh: &Shell) -> Result<()> {
    let mut pins = String::new();
    for name in crates(sh)? {
        let repo = PathBuf::from("..").join(&name);
        let rev = cmd!(sh, "git -C {repo} rev-parse HEAD").read()?;
        pins.push_str(&format!("{name} {rev}\n"));
    }
    sh.write_file(LOCK, pins)?;
    Ok(())
}

pub fn restore(sh: &Shell) -> Result<()> {
    let mut expected = crates(sh)?;
    let lock = sh.read_file(LOCK)?;
    let mut pins = Vec::new();
    for line in lock.lines() {
        let (name, rev) = line.split_once(' ').context("Invalid Commkit lock entry")?;
        ensure!(
            expected.remove(name) && rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid pin for {name}. Run cargo xtask update"
        );
        pins.push((name, rev));
    }
    ensure!(
        expected.is_empty(),
        "Missing pins for {expected:?}. Run cargo xtask update"
    );

    for (name, rev) in pins {
        let repo = PathBuf::from("..").join(name);
        if !repo.exists() {
            let url = format!("https://github.com/commkit-rs/{name}.git");
            cmd!(sh, "git init --quiet {repo}").run()?;
            cmd!(sh, "git -C {repo} fetch --quiet --depth=1 {url} {rev}").run()?;
            cmd!(sh, "git -C {repo} checkout --quiet --detach FETCH_HEAD").run()?;
        }
        ensure!(
            cmd!(sh, "git -C {repo} rev-parse HEAD").read()? == rev,
            "{name} is not at the pinned revision {rev}"
        );
    }
    Ok(())
}
