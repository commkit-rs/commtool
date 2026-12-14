#[cfg(feature = "desktop")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use resvg::{tiny_skia, usvg};
    use std::{env, fs, path::PathBuf};

    const LOGO: &str = "../commkit/resources/icon.svg";
    println!("cargo:rerun-if-changed={LOGO}");
    let tree = usvg::Tree::from_data(&fs::read(LOGO)?, &usvg::Options::default())?;
    let out = PathBuf::from(env::var("OUT_DIR")?);
    let render = |size| -> Vec<u8> {
        let mut pixmap = tiny_skia::Pixmap::new(size, size).unwrap();
        let scale = size as f32 / tree.size().width();
        let transform = tiny_skia::Transform::from_scale(scale, scale);
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        // Both ICO and Tao expect straight alpha.
        pixmap
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let c = pixel.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect()
    };
    let target = env::var("CARGO_CFG_TARGET_OS")?;
    if target == "linux" {
        fs::write(out.join("commkit.rgba"), render(64))?;
    }
    #[cfg(windows)]
    if target == "windows" {
        use ico::{IconDir, IconDirEntry, IconImage, ResourceType};
        let mut icons = IconDir::new(ResourceType::Icon);
        for size in [16, 20, 24, 32, 40, 48, 64, 96, 128, 256] {
            icons.add_entry(IconDirEntry::encode(&IconImage::from_rgba_data(
                size,
                size,
                render(size),
            ))?);
        }
        let path = out.join("commkit.ico");
        icons.write(fs::File::create(&path)?)?;
        winresource::WindowsResource::new()
            .set_icon(&path.to_string_lossy())
            .compile()?;
    }
    Ok(())
}

#[cfg(not(feature = "desktop"))]
fn main() {}
