use std::{fs, path::Path};

use trading_infra::storage::directory_publish::{
    publish_idempotent_directory, publish_new_directory, unique_staging_path, valid_artifact_id,
};

const CONTENT_FILES: &[&str] = &["value.txt"];

fn test_root(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "trading-directory-publish-{name}-{}",
        std::process::id()
    ))
}

#[test]
fn publishes_a_new_directory_after_population_succeeds() {
    let root = test_root("success");
    let _ = fs::remove_dir_all(&root);
    let output = root.join("artifact");

    publish_new_directory(&output, "test artifact", "test artifact", |staging| {
        fs::write(staging.join("value.txt"), b"complete")?;
        Ok(())
    })
    .unwrap();

    assert_eq!(fs::read(output.join("value.txt")).unwrap(), b"complete");
    assert!(!temporary_path(&output).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn refuses_to_replace_an_existing_output_directory() {
    let root = test_root("existing-output");
    let _ = fs::remove_dir_all(&root);
    let output = root.join("artifact");
    fs::create_dir_all(&output).unwrap();

    let error =
        publish_new_directory(&output, "test artifact", "test artifact", |_| Ok(())).unwrap_err();

    assert!(
        error
            .to_string()
            .contains("test artifact output already exists")
    );
    assert!(output.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn removes_the_temporary_directory_when_population_fails() {
    let root = test_root("population-failure");
    let _ = fs::remove_dir_all(&root);
    let output = root.join("artifact");

    let error = publish_new_directory(&output, "test artifact", "test artifact", |staging| {
        fs::write(staging.join("partial.txt"), b"partial")?;
        anyhow::bail!("injected population failure")
    })
    .unwrap_err();

    assert!(error.to_string().contains("injected population failure"));
    assert!(!output.exists());
    assert!(!temporary_path(&output).exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn refuses_to_reuse_an_existing_temporary_directory() {
    let root = test_root("existing-temporary");
    let _ = fs::remove_dir_all(&root);
    let output = root.join("artifact");
    let temporary = temporary_path(&output);
    fs::create_dir_all(&temporary).unwrap();

    let error =
        publish_new_directory(&output, "test artifact", "test artifact", |_| Ok(())).unwrap_err();

    assert_eq!(
        error.to_string(),
        "test artifact temporary directory already exists"
    );
    assert!(temporary.exists());
    fs::remove_dir_all(root).unwrap();
}

fn temporary_path(output: &Path) -> std::path::PathBuf {
    output.parent().unwrap().join(format!(
        ".{}.tmp-{}",
        output.file_name().unwrap().to_string_lossy(),
        std::process::id()
    ))
}

#[test]
fn idempotent_publish_reuses_an_identical_existing_directory() {
    let root = test_root("idempotent-reuse");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let output = root.join("artifact");
    let first_staging = root.join(".artifact.first");
    let second_staging = root.join(".artifact.second");
    fs::create_dir(&first_staging).unwrap();

    let first = publish_idempotent_directory(
        &first_staging,
        &output,
        CONTENT_FILES,
        "test dataset",
        |staging| {
            fs::write(staging.join("value.txt"), b"stable")?;
            Ok(7_u8)
        },
        |path, _| verify_value(path, b"stable"),
        finalize_directory,
    )
    .unwrap();
    fs::create_dir(&second_staging).unwrap();
    let second = publish_idempotent_directory(
        &second_staging,
        &output,
        CONTENT_FILES,
        "test dataset",
        |staging| {
            fs::write(staging.join("value.txt"), b"stable")?;
            Ok(9_u8)
        },
        |path, _| verify_value(path, b"stable"),
        finalize_directory,
    )
    .unwrap();

    assert_eq!(first, 7);
    assert_eq!(second, 9);
    assert!(!first_staging.exists());
    assert!(!second_staging.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn idempotent_publish_rejects_different_existing_content_and_cleans_staging() {
    let root = test_root("idempotent-conflict");
    let _ = fs::remove_dir_all(&root);
    let output = root.join("artifact");
    let staging = root.join(".artifact.staging");
    fs::create_dir_all(&output).unwrap();
    fs::create_dir(&staging).unwrap();
    fs::write(output.join("value.txt"), b"old").unwrap();

    let error = publish_idempotent_directory(
        &staging,
        &output,
        CONTENT_FILES,
        "test dataset",
        |path| {
            fs::write(path.join("value.txt"), b"new")?;
            Ok(())
        },
        |_, _| Ok(()),
        finalize_directory,
    )
    .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("already exists with different content")
    );
    assert_eq!(fs::read(output.join("value.txt")).unwrap(), b"old");
    assert!(!staging.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn idempotent_publish_cleans_staging_when_population_fails() {
    let root = test_root("idempotent-population-failure");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let output = root.join("artifact");
    let staging = root.join(".artifact.staging");
    fs::create_dir(&staging).unwrap();

    let error = publish_idempotent_directory::<()>(
        &staging,
        &output,
        CONTENT_FILES,
        "test dataset",
        |path| {
            fs::write(path.join("value.txt"), b"partial")?;
            anyhow::bail!("injected idempotent population failure")
        },
        |_, _| Ok(()),
        finalize_directory,
    )
    .unwrap_err();

    assert!(
        error
            .to_string()
            .contains("injected idempotent population failure")
    );
    assert!(!output.exists());
    assert!(!staging.exists());
    fs::remove_dir_all(root).unwrap();
}

fn verify_value(path: &Path, expected: &[u8]) -> anyhow::Result<()> {
    anyhow::ensure!(
        fs::read(path.join("value.txt"))? == expected,
        "value mismatch"
    );
    Ok(())
}

fn finalize_directory(staging: &Path, output: &Path) -> anyhow::Result<()> {
    fs::rename(staging, output)?;
    Ok(())
}

#[test]
fn artifact_ids_are_safe_single_path_components() {
    for valid in ["m0_20260822", "lead-5m.v2", "A1"] {
        assert!(valid_artifact_id(valid), "{valid}");
    }
    for invalid in ["", ".", "..", "with/slash", "with space"] {
        assert!(!valid_artifact_id(invalid), "{invalid}");
    }
    assert!(!valid_artifact_id(&"x".repeat(129)));
}

#[test]
fn staging_paths_preserve_the_dataset_id_and_are_unique() {
    let parent = Path::new("artifacts/datasets");
    let first = unique_staging_path(parent, "m0-v1");
    let second = unique_staging_path(parent, "m0-v1");

    assert_ne!(first, second);
    assert_eq!(first.parent(), Some(parent));
    assert!(
        first
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".m0-v1.tmp.")
    );
}
