#[cfg(feature = "desktop")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use resvg::{tiny_skia, usvg};
    use std::{env, fs, path::PathBuf};

    let logo = usvg::Tree::from_str(
        include_str!("resources/icon.svg"),
        &usvg::Options::default(),
    )?;
    // Native window icons have no CSS foreground. Use the blue from the app logo.
    let catfish = usvg::Tree::from_str(
        &include_str!("resources/catfish.svg").replace("currentColor", "#648BB8"),
        &usvg::Options::default(),
    )?;
    let out = PathBuf::from(env::var("OUT_DIR")?);
    let rasterize = |tree: &usvg::Tree, width, height| {
        let mut pixmap = tiny_skia::Pixmap::new(width, height).unwrap();
        let scale = width as f32 / tree.size().width();
        let top = (height as f32 - scale * tree.size().height()) / 2.0;
        let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(0.0, top);
        resvg::render(tree, transform, &mut pixmap.as_mut());
        pixmap
    };
    let render = |tree: &usvg::Tree, size| -> Vec<u8> {
        // Both ICO and egui expect straight alpha.
        rasterize(tree, size, size)
            .pixels()
            .iter()
            .flat_map(|pixel| {
                let c = pixel.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect()
    };
    fs::write(out.join("commkit.rgba"), render(&logo, 64))?;
    fs::write(out.join("catfish.rgba"), render(&catfish, 64))?;
    for entry in fs::read_dir("resources")? {
        let path = entry?.path();
        if path.extension().is_some_and(|s| s == "svg") {
            let svg = fs::read_to_string(&path)?.replace("currentColor", "#ffffff");
            let tree = usvg::Tree::from_str(&svg, &usvg::Options::default())?;
            fs::write(
                out.join(path.file_name().unwrap()).with_extension("mask"),
                // Concatenated RGBA rasters, indexed by physical size in widgets::glyph.
                (12..=48)
                    .flat_map(|size| render(&tree, size))
                    .collect::<Vec<_>>(),
            )?;
        }
    }
    #[cfg(windows)]
    if env::var("CARGO_CFG_TARGET_OS")? == "windows" {
        use ico::{IconDir, IconDirEntry, IconImage, ResourceType};
        for (name, tree) in [("commkit", &logo), ("catfish", &catfish)] {
            let mut icons = IconDir::new(ResourceType::Icon);
            for size in [16, 20, 24, 32, 40, 48, 64, 96, 128, 256] {
                icons.add_entry(IconDirEntry::encode(&IconImage::from_rgba_data(
                    size,
                    size,
                    render(tree, size),
                ))?);
            }
            icons.write(fs::File::create(out.join(format!("{name}.ico")))?)?;
        }
        rasterize(&logo, 192, 192).save_png(out.join("wizard-small.png"))?;
        // Inno Setup's welcome and finish pages use a 164:314 image panel.
        rasterize(&logo, 328, 628).save_png(out.join("wizard.png"))?;
        winresource::WindowsResource::new()
            .set_icon(&out.join("commkit.ico").to_string_lossy())
            .set_icon_with_id(&out.join("catfish.ico").to_string_lossy(), "2")
            .compile()?;
    }
    Ok(())
}

#[cfg(not(feature = "desktop"))]
fn main() {}
