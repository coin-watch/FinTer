use anyhow::anyhow;
use gpui::{AssetSource, Result, SharedString};
use rust_embed::RustEmbed;
use std::borrow::Cow;

/// An asset source that loads assets from the `./assets` folder.
///
/// Font faces are listed one by one on purpose: every listed file is embedded in
/// the binary, and the upstream Nerd Font release ships six families of sixteen
/// weights (~223 MB in total). The app only ever asks for the family
/// `JetBrainsMono Nerd Font` (see `src/data/theme.rs`), and only for the upright
/// and italic Regular / Medium / SemiBold / Bold faces that its `FontWeight` and
/// markdown (`TextMark::italic`) call sites can select, so the other faces stay
/// out of the binary. Adding a face here should be a deliberate act: confirm a
/// weight or style in `src/` can actually reach it first.
#[derive(RustEmbed)]
#[folder = "./assets"] // This points to your asset directory
#[include = "icons/**/*.svg"] // This specifies which files to embed
#[include = "icons/**/*.png"] // This specifies which files to embed
#[include = "*.png"] // Root png files like app-icon.png
// JetBrains Mono Nerd Font, upright faces.
#[include = "JetBrainsMono/JetBrainsMonoNerdFont-Regular.ttf"]
#[include = "JetBrainsMono/JetBrainsMonoNerdFont-Medium.ttf"]
#[include = "JetBrainsMono/JetBrainsMonoNerdFont-SemiBold.ttf"]
#[include = "JetBrainsMono/JetBrainsMonoNerdFont-Bold.ttf"]
// JetBrains Mono Nerd Font, italic faces (markdown emphasis and link URIs).
#[include = "JetBrainsMono/JetBrainsMonoNerdFont-Italic.ttf"]
#[include = "JetBrainsMono/JetBrainsMonoNerdFont-MediumItalic.ttf"]
#[include = "JetBrainsMono/JetBrainsMonoNerdFont-SemiBoldItalic.ttf"]
#[include = "JetBrainsMono/JetBrainsMonoNerdFont-BoldItalic.ttf"]
pub struct CustomAssets;

impl AssetSource for CustomAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.is_empty() {
            return Ok(None);
        }

        Self::get(path)
            .map(|f| Some(f.data))
            .ok_or_else(|| anyhow!("could not find asset at path \"{path}\""))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(Self::iter()
            .filter_map(|p| p.starts_with(path).then(|| p.into()))
            .collect())
    }
}
