use std::{fs, path::Path};

use trading_infra::storage::directory_publish::publish_new_directory;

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
