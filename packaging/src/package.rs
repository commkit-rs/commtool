use anyhow::{Context, Result, bail, ensure};
use std::{
    env,
    path::{Path, PathBuf},
};
use xshell::{Shell, cmd};

pub fn build(sh: &Shell, portable_only: bool) -> Result<()> {
    sh.create_dir("target/dist")?;
    let manifest = sh.read_file("Cargo.toml")?.parse::<toml::Table>()?;
    let version = manifest["package"]["version"]
        .as_str()
        .context("Missing package version")?;
    match env::consts::OS {
        "windows" => windows(sh, version, portable_only),
        "macos" => macos(sh, version),
        "linux" => linux(sh),
        os => bail!("No Commtool package for {os}"),
    }
}

fn windows(sh: &Shell, version: &str, portable_only: bool) -> Result<()> {
    let messages = cmd!(
        sh,
        "cargo build --locked --release --target x86_64-pc-windows-msvc --message-format=json-render-diagnostics"
    )
    .env(
        "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS",
        "-C target-feature=+crt-static",
    )
    .read()?;
    let stage = sh.create_temp_dir()?;
    let dir = stage.path();
    sh.copy_file(
        "target/x86_64-pc-windows-msvc/release/commtool.exe",
        dir.join("commtool.exe"),
    )?;
    sh.copy_file("LICENSE", dir.join("LICENSE"))?;
    sh.write_file(
        dir.join("commtool.portable"),
        "Keep Commtool settings beside the executable.\n",
    )?;
    cmd!(sh,"tar.exe -acf target/dist/Commtool-Windows-x64-Portable.zip -C {dir} commtool.exe commtool.portable LICENSE").run()?;
    if portable_only {
        return Ok(());
    }

    // Use the active Cargo build's icon, even when old build directories still exist.
    let assets = messages
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|msg| msg["reason"] == "build-script-executed")
        .filter_map(|msg| msg["out_dir"].as_str().map(PathBuf::from))
        .find(|out| out.join("commkit.ico").is_file())
        .context("Missing Commtool installer artwork")?;
    let programs = PathBuf::from(sh.var("ProgramFiles(x86)")?);
    let compiler = programs.join("Inno Setup 6/ISCC.exe");
    let compiler = if compiler.exists() {
        compiler
    } else {
        PathBuf::from("ISCC.exe")
    };
    let bootstrap = "target/MicrosoftEdgeWebview2Setup.exe";
    if !sh.path_exists(bootstrap) {
        cmd!(sh, "curl.exe -fsSL --retry 3 -o {bootstrap} https://go.microsoft.com/fwlink/p/?LinkId=2124703").run()?;
    }
    // Verify the downloaded Microsoft runtime before including it in our unsigned installer.
    let verify = sh
        .read_dir(programs.join("Windows Kits/10/bin"))?
        .into_iter()
        .map(|dir| dir.join("x64/signtool.exe"))
        .filter(|path| path.is_file())
        .max()
        .context("The Windows SDK is required to verify WebView2")?;
    let signature = cmd!(sh, "{verify} verify /pa /v {bootstrap}").read()?;
    ensure!(
        signature
            .lines()
            .any(|line| line.trim() == "Issued to: Microsoft Corporation"),
        "Unexpected WebView2 publisher"
    );
    cmd!(
        sh,
        "{compiler} /DAppVersion={version} /DAppAssets={assets} packaging/windows/installer.iss"
    )
    .run()?;
    Ok(())
}

fn icon(sh: &Shell, size: u32, path: &Path) -> Result<()> {
    let size = size.to_string();
    cmd!(
        sh,
        "rsvg-convert -w {size} -h {size} resources/icon.svg -o {path}"
    )
    .run()?;
    Ok(())
}

fn macos(sh: &Shell, version: &str) -> Result<()> {
    cmd!(
        sh,
        "rustup target add aarch64-apple-darwin x86_64-apple-darwin"
    )
    .run()?;
    cmd!(
        sh,
        "cargo build --locked --release --target aarch64-apple-darwin --target x86_64-apple-darwin"
    )
    .env("MACOSX_DEPLOYMENT_TARGET", "11.0")
    .run()?;

    let temp = sh.create_temp_dir()?;
    let stage = temp.path().join("image");
    let app = stage.join("Commtool.app/Contents");
    let bin = sh.create_dir(app.join("MacOS"))?.join("commtool");
    let resources = sh.create_dir(app.join("Resources"))?;
    cmd!(sh,"lipo -create target/aarch64-apple-darwin/release/commtool target/x86_64-apple-darwin/release/commtool -output {bin}").run()?;
    cmd!(sh, "lipo {bin} -verify_arch arm64 x86_64").run()?;
    cmd!(sh, "{bin} --services OBD-II").ignore_stdout().run()?;

    let plist = app.join("Info.plist");
    sh.write_file(
        &plist,
        sh.read_file("packaging/macos/Info.plist")?
            .replace("@VERSION@", version),
    )?;
    cmd!(sh, "plutil -lint {plist}").run()?;
    sh.copy_file("LICENSE", resources.join("LICENSE"))?;
    let icons = sh.create_dir(temp.path().join("Commtool.iconset"))?;
    for size in [16, 32, 128, 256, 512] {
        icon(sh, size, &icons.join(format!("icon_{size}x{size}.png")))?;
        icon(
            sh,
            size * 2,
            &icons.join(format!("icon_{size}x{size}@2x.png")),
        )?;
    }
    let icns = resources.join("Commtool.icns");
    cmd!(sh, "iconutil -c icns {icons} -o {icns}").run()?;
    cmd!(sh, "ln -s /Applications {stage}").run()?;
    let image = "target/dist/Commtool-macOS.dmg";
    cmd!(
        sh,
        "hdiutil create -ov -volname Commtool -srcfolder {stage} -format UDZO {image}"
    )
    .run()?;
    cmd!(sh, "hdiutil verify {image}").run()?;
    Ok(())
}

fn linux(sh: &Shell) -> Result<()> {
    cmd!(sh, "cargo build --release --locked").run()?;
    let temp = sh.create_temp_dir()?;
    let tools = temp.path();
    let deploy = tools.join("linuxdeploy");
    let gtk = tools.join("linuxdeploy-plugin-gtk.sh");
    let version = "1-alpha-20251107-1";
    let url = format!(
        "https://github.com/linuxdeploy/linuxdeploy/releases/download/{version}/linuxdeploy-x86_64.AppImage"
    );
    cmd!(sh, "curl -fsSL --retry 3 -o {deploy} {url}").run()?;
    ensure!(
        crate::sha256(&deploy)?
            == "c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d",
        "linuxdeploy checksum mismatch"
    );
    let url = "https://raw.githubusercontent.com/linuxdeploy/linuxdeploy-plugin-gtk/7a3fbc31a9e5075073ff8790f26effbac5f84453/linuxdeploy-plugin-gtk.sh";
    cmd!(sh, "curl -fsSL --retry 3 -o {gtk} {url}").run()?;
    // The GTK plugin writes an unconditional AppRun hook. Let our launcher
    // source it only when using the bundled desktop stack.
    let plugin = sh.read_file(&gtk)?;
    sh.write_file(
        &gtk,
        format!("{plugin}\nmv \"$APPDIR/apprun-hooks/linuxdeploy-plugin-gtk.sh\" \"$APPDIR/gtk-settings.sh\"\n"),
    )?;
    cmd!(sh, "chmod +x {deploy} {gtk}").run()?;

    let app = tools.join("AppDir");
    let png = tools.join("commtool.png");
    icon(sh, 256, &png)?;
    let docs = sh.create_dir(app.join("usr/share/doc/commtool"))?;
    sh.copy_file("LICENSE", docs.join("LICENSE"))?;

    // WebKit spawns helpers which ELF dependency discovery cannot find.
    let webkit = Path::new("/usr/lib/x86_64-linux-gnu/webkit2gtk-4.1");
    for helper in ["WebKitWebProcess", "WebKitNetworkProcess"] {
        ensure!(webkit.join(helper).is_file(), "Missing {helper}");
    }
    let lib = sh.create_dir(app.join("usr/lib/x86_64-linux-gnu"))?;
    cmd!(sh, "cp -a {webkit} {lib}").run()?;
    sh.create_dir(app.join("usr/lib/gio/modules"))?;
    sh.create_dir(app.join("apprun-hooks"))?;
    sh.copy_file(
        "packaging/linux/runtime.sh",
        app.join("apprun-hooks/runtime.sh"),
    )?;

    let image = env::current_dir()?.join("target/dist/Commtool-Linux-x86_64.AppImage");
    let path = format!("{}:{}", tools.display(), sh.var("PATH")?);
    cmd!(sh,"{deploy} --appdir {app} --executable target/release/commtool --desktop-file packaging/linux/commtool.desktop --icon-file {png} --plugin gtk --output appimage")
        .env("PATH",path).env("APPIMAGE_EXTRACT_AND_RUN","1").env("ARCH","x86_64")
        .env("DEPLOY_GTK_VERSION","3").env("NO_STRIP","1").env("OUTPUT",&image).run()?;
    cmd!(sh, "{image} --appimage-extract-and-run --services OBD-II")
        .ignore_stdout()
        .run()?;
    Ok(())
}
