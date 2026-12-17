# Commtool releases

Branch pushes publish an unsigned prerelease for each pushed commit. Push a tag such as `v0.1.0` for a regular release. Set the application version in `Cargo.toml` before tagging.

Run `cargo xtask restore` to fetch missing sibling repositories. After pushing Commkit changes, run `cargo xtask update` and commit `packaging/commkit.lock` to use those revisions in CI.

Run `cargo xtask package` to build for the current platform in `target/dist`. Windows uses Inno Setup 6 and the Windows SDK. Use `cargo xtask portable` for the ZIP alone. macOS and Linux use `rsvg-convert` for the icon.

The portable ZIP keeps buffer settings beside `commtool.exe` while `commtool.portable` is present. It requires the WebView2 runtime.
