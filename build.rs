#[cfg(feature = "desktop")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use resvg::{tiny_skia, usvg};
    use std::{env, fs, path::PathBuf};

    let tree = usvg::Tree::from_str(
        include_str!("resources/icon.svg"),
        &usvg::Options::default(),
    )?;
    let out = PathBuf::from(env::var("OUT_DIR")?);
    let logo = |width, height| {
        let mut pixmap = tiny_skia::Pixmap::new(width, height).unwrap();
        let scale = width as f32 / tree.size().width();
        let top = (height as f32 - scale * tree.size().height()) / 2.0;
        let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(0.0, top);
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        pixmap
    };
    let render = |size| -> Vec<u8> {
        // Both ICO and Tao expect straight alpha.
        logo(size, size)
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
        logo(192, 192).save_png(out.join("wizard-small.png"))?;
        // Inno Setup's welcome and finish pages use a 164:314 image panel.
        logo(328, 628).save_png(out.join("wizard.png"))?;
        winresource::WindowsResource::new()
            .set_icon(&path.to_string_lossy())
            .compile()?;
    }
    Ok(())
}

#[cfg(not(feature = "desktop"))]
fn main() {}
