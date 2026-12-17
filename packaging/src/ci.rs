use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};
use xshell::{Shell, cmd};

pub fn plan(sh: &Shell) -> Result<()> {
    let mut commits = Vec::new();
    if sh.var("GITHUB_REF_TYPE")? == "branch" {
        let push: serde_json::Value =
            serde_json::from_str(&sh.read_file(sh.var("GITHUB_EVENT_PATH")?)?)?;
        if let Some(pushed) = push["commits"].as_array() {
            for commit in pushed {
                commits.push(
                    commit["id"]
                        .as_str()
                        .context("Missing commit ID")?
                        .to_owned(),
                );
            }
        }
    }
    let head = sh.var("GITHUB_SHA")?;
    if !commits.contains(&head) {
        commits.push(head);
    }
    let mut output = OpenOptions::new()
        .append(true)
        .create(true)
        .open(sh.var("GITHUB_OUTPUT")?)?;
    writeln!(output, "commits={}", serde_json::to_string(&commits)?)?;
    Ok(())
}

const PACKAGES: [&str; 4] = [
    "Windows-x64-Setup.exe",
    "Windows-x64-Portable.zip",
    "macOS.dmg",
    "Linux-x86_64.AppImage",
];

pub fn publish(sh: &Shell, dry_run: bool) -> Result<()> {
    let revision = sh.var("REVISION")?;
    ensure!(
        revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid revision"
    );
    let (tag, label, flags) = if sh.var("GITHUB_REF_TYPE")? == "tag" {
        let tag = sh.var("GITHUB_REF_NAME")?;
        let label = tag.replace(
            |c: char| !c.is_ascii_alphanumeric() && !".-+_".contains(c),
            "_",
        );
        (tag, label, vec!["--verify-tag"])
    } else {
        (
            format!("pre-{revision}"),
            format!("pre-{}", &revision[..12]),
            vec!["--target", &revision, "--prerelease", "--latest=false"],
        )
    };

    let dist = Path::new("target/dist");
    let stage = sh.create_temp_dir()?;
    let mut sums = String::new();
    let mut assets = Vec::new();
    for suffix in PACKAGES {
        let src = dist.join(format!("Commtool-{suffix}"));
        ensure!(
            fs::metadata(&src)
                .with_context(|| src.display().to_string())?
                .len()
                > 0,
            "Empty artifact {}",
            src.display()
        );
        let name = format!("Commtool-{label}-{suffix}");
        let dest = stage.path().join(&name);
        fs::copy(src, &dest)?;
        sums.push_str(&format!("{}  {name}\n", crate::sha256(&dest)?));
        assets.push(dest);
    }
    let checksums = stage.path().join("SHA256SUMS");
    fs::write(&checksums, &sums)?;
    assets.push(checksums);
    println!("{sums}");

    let title = format!("Commtool {label}");
    let notes = format!("Unsigned builds of {revision}. Windows requires the WebView2 runtime.");
    let release = cmd!(
        sh,
        "gh release create {tag} {flags...} --title {title} --notes {notes} {assets...}"
    );
    if dry_run {
        println!("{release}");
        return Ok(());
    }
    let existing = cmd!(sh, "gh release view {tag} --json isDraft --jq .isDraft")
        .ignore_status()
        .read()?;
    if existing == "false" {
        println!("Already published {tag}");
    } else {
        release.run()?;
    }
    Ok(())
}
