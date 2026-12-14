#[cfg(all(windows, feature = "desktop"))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use ico::{IconDir, IconDirEntry, IconImage, ResourceType};
    use resvg::{tiny_skia, usvg};
    use std::{env, fs, path::PathBuf};

    if env::var("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(());
    }
    const LOGO: &str = "../commkit/resources/icon.svg";
    println!("cargo:rerun-if-changed={LOGO}");
    let tree = usvg::Tree::from_data(&fs::read(LOGO)?, &usvg::Options::default())?;
    let mut icons = IconDir::new(ResourceType::Icon);
    for size in [16, 20, 24, 32, 40, 48, 64, 96, 128, 256] {
        let mut pixmap = tiny_skia::Pixmap::new(size, size).unwrap();
        let scale = size as f32 / tree.size().width();
        let transform = tiny_skia::Transform::from_scale(scale, scale);
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        // ICO expects straight alpha, including along antialiased edges.
        let rgba = pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let c = pixel.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect();
        icons.add_entry(IconDirEntry::encode(&IconImage::from_rgba_data(
            size, size, rgba,
        ))?);
    }
    let path = PathBuf::from(env::var("OUT_DIR")?).join("commkit.ico");
    icons.write(fs::File::create(&path)?)?;
    winresource::WindowsResource::new()
        .set_icon(&path.to_string_lossy())
        .compile()?;
    Ok(())
}

#[cfg(not(all(windows, feature = "desktop")))]
fn main() {}
