use std::{fs, path::Path};

use anyhow::{Context, ensure};

pub fn publish_new_directory(
    output_dir: &Path,
    output_kind: &str,
    directory_kind: &str,
    populate: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    ensure!(
        !output_dir.exists(),
        "{} output already exists: {}",
        output_kind,
        output_dir.display()
    );
    let parent = output_dir.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let file_name = output_dir
        .file_name()
        .and_then(|value| value.to_str())
        .with_context(|| format!("{directory_kind} output directory name is invalid"))?;
    let temporary = parent.join(format!(".{file_name}.tmp-{}", std::process::id()));
    ensure!(
        !temporary.exists(),
        "{directory_kind} temporary directory already exists"
    );
    fs::create_dir(&temporary)?;

    let result = populate(&temporary).and_then(|()| {
        fs::rename(&temporary, output_dir)?;
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_dir_all(&temporary);
    }
    result
}
