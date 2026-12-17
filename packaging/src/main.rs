mod ci;
mod deps;
mod package;

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};
use std::{env, fs::File, io, path::Path};
use xshell::Shell;

fn main() -> Result<()> {
    env::set_current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())?;
    let sh = Shell::new()?;
    let args: Vec<_> = env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["update"] => deps::update(&sh),
        ["restore"] => deps::restore(&sh),
        ["package"] => package::build(&sh, false),
        ["portable"] if cfg!(windows) => package::build(&sh, true),
        ["plan"] => ci::plan(&sh),
        ["publish"] => ci::publish(&sh, false),
        ["publish", "--dry-run"] => ci::publish(&sh, true),
        _ => bail!(
            "Usage: cargo xtask update | restore | package | portable | plan | publish [--dry-run]"
        ),
    }
}

fn sha256(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}
