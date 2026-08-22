use std::{
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

use anyhow::Context;

pub fn paths_refer_same_location(left: &Path, right: &Path) -> anyhow::Result<bool> {
    Ok(normalize(left)? == normalize(right)?)
}

fn normalize(path: &Path) -> anyhow::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut lexical = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => lexical.push(prefix.as_os_str()),
            Component::RootDir => lexical.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            Component::Normal(part) => lexical.push(part),
        }
    }

    let mut existing = lexical.as_path();
    let mut missing = Vec::<OsString>::new();
    while !existing.exists() {
        let name = existing
            .file_name()
            .with_context(|| format!("cannot resolve research path {}", path.display()))?;
        missing.push(name.to_os_string());
        existing = existing
            .parent()
            .with_context(|| format!("cannot resolve research path {}", path.display()))?;
    }
    let mut normalized = std::fs::canonicalize(existing)
        .with_context(|| format!("failed to resolve research path {}", path.display()))?;
    for component in missing.into_iter().rev() {
        normalized.push(component);
    }
    Ok(normalized)
}
