//! Local package manifests and project entry-point resolution.
use std::{
    fs,
    path::{Path, PathBuf},
};

/// A local package rooted at a directory containing Infinity.toml.
#[derive(Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    pub entry: PathBuf,
}

fn name_is_valid(name: &str) -> bool {
    !name.is_empty()
        && name.as_bytes()[0].is_ascii_alphabetic()
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

impl Package {
    pub fn load(directory: &Path) -> Result<Self, String> {
        let root = directory.canonicalize().map_err(|e| e.to_string())?;
        let path = root.join("Infinity.toml");
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let manifest = text.parse::<toml::Table>().map_err(|e| e.to_string())?;
        let package = manifest
            .get("package")
            .and_then(toml::Value::as_table)
            .ok_or("missing [package]")?;
        let name = package
            .get("name")
            .and_then(toml::Value::as_str)
            .filter(|name| name_is_valid(name))
            .ok_or("package.name needs a valid package name")?;
        let entry = package
            .get("entry")
            .and_then(toml::Value::as_str)
            .unwrap_or("src/main.inf");
        let relative = Path::new(entry);
        if !relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err("package.entry must be a relative path inside the package".into());
        }
        let entry = root
            .join(relative)
            .canonicalize()
            .map_err(|e| format!("{entry}: {e}"))?;
        if !entry.starts_with(&root)
            || !entry.is_file()
            || entry.extension().is_none_or(|x| x != "inf")
        {
            return Err("package.entry must be an .inf file inside the package".into());
        }
        Ok(Self {
            name: name.into(),
            entry,
        })
    }
}

/// Create a starter package in a new directory.
pub fn create(directory: &Path) -> Result<Package, String> {
    let name = directory
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| name_is_valid(n))
        .ok_or("project directory must end with a valid package name")?;
    fs::create_dir(directory).map_err(|e| e.to_string())?;
    fs::create_dir(directory.join("src")).map_err(|e| e.to_string())?;
    fs::write(
        directory.join("src/main.inf"),
        "fn main() { print(\"Hello, INFINITY!\"); }\n",
    )
    .map_err(|e| e.to_string())?;
    fs::write(
        directory.join("Infinity.toml"),
        format!("[package]\nname = \"{name}\"\nentry = \"src/main.inf\"\n"),
    )
    .map_err(|e| e.to_string())?;
    Package::load(directory)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_cannot_escape_manifest_strings() {
        assert!(name_is_valid("hello-world"));
        assert!(!name_is_valid("a\"b"));
        assert!(!name_is_valid("../something"));
    }
}
