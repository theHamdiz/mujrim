//! Bundled and user-imported UI fonts.

use std::fs;
use std::path::{Path, PathBuf};

use super::settings::{DEFAULT_MONO_FONT, DEFAULT_UI_FONT};

/// The font of the app, in every weight.
pub static ONEST: &[u8] = include_bytes!("../../assets/fonts/Onest.ttf");

const SYSTEM_TEXT: &str = "sans-serif";
const SYSTEM_NUMBERS: &str = "monospace";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontChoice {
    pub family: String,
}

impl std::fmt::Display for FontChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self.family.as_str() {
            SYSTEM_TEXT | SYSTEM_NUMBERS => "Font of the system",
            family => family,
        })
    }
}

/// What text can be set in: our font, those of the person, and the one of the system.
pub fn for_text(own: &[String]) -> Vec<FontChoice> {
    choices(DEFAULT_UI_FONT, own, SYSTEM_TEXT)
}

/// The same for scores, clocks and lines of engines.
pub fn for_numbers(own: &[String]) -> Vec<FontChoice> {
    choices(DEFAULT_MONO_FONT, own, SYSTEM_NUMBERS)
}

fn choices(ours: &str, own: &[String], system: &str) -> Vec<FontChoice> {
    let families = std::iter::once(ours)
        .chain(own.iter().map(String::as_str))
        .chain([system]);
    families
        .map(|family| FontChoice {
            family: family.to_owned(),
        })
        .collect()
}

pub fn user_font_dir() -> PathBuf {
    super::storage::config_dir().join("fonts")
}

pub fn is_font_file(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()).map(|ext| ext.to_ascii_lowercase()),
        Some(ext) if matches!(ext.as_str(), "ttf" | "otf" | "ttc")
    )
}

pub fn import_font_file(source: &Path) -> Result<PathBuf, String> {
    if source
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("font file name is not allowed".to_owned());
    }
    if !is_font_file(source) {
        return Err("Choose a .ttf, .otf, or .ttc font file.".to_owned());
    }
    let name = source
        .file_name()
        .ok_or_else(|| "invalid font path".to_owned())?
        .to_string_lossy()
        .into_owned();
    if name.contains("..") || name.contains('/') || name.contains('\\') {
        return Err("font file name is not allowed".to_owned());
    }
    let dest_dir = user_font_dir();
    fs::create_dir_all(&dest_dir)
        .map_err(|error| format!("failed to create font folder: {error}"))?;
    let dest = dest_dir.join(&name);
    fs::copy(source, &dest).map_err(|error| format!("failed to copy font: {error}"))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_defaults_come_first() {
        let own = ["Fira Sans".to_owned()];
        let names =
            |fonts: Vec<FontChoice>| fonts.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            names(for_text(&own)),
            [DEFAULT_UI_FONT, "Fira Sans", "Font of the system"]
        );
        assert_eq!(
            names(for_numbers(&[])),
            [DEFAULT_MONO_FONT, "Font of the system"]
        );
    }

    #[test]
    fn font_file_filter_accepts_open_type() {
        assert!(is_font_file(Path::new("Onest.ttf")));
        assert!(is_font_file(Path::new("Custom.OTF")));
        assert!(!is_font_file(Path::new("notes.txt")));
        assert!(!is_font_file(Path::new("escape.bin")));
    }

    #[test]
    fn import_rejects_path_traversal_names() {
        let err = import_font_file(Path::new("../evil.ttf")).unwrap_err();
        assert!(err.contains("allowed") || err.contains("Choose"));
    }

    #[test]
    fn import_copies_a_font_into_user_font_dir() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/Onest.ttf");
        let dest = import_font_file(&source).expect("copy");
        assert!(dest.exists());
        let _ = fs::remove_file(dest);
    }
}
