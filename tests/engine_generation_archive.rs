use std::{
    fs,
    path::{Path, PathBuf},
};

use trading_system::{
    archive::{ArchiveOptions, archive_generation, plan_generation, verify_archive},
    config::Config,
};

fn fixture(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "engine-generation-archive-{label}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ))
}

fn write_config(root: &Path, config: &Config) -> PathBuf {
    let path = root.join("config.yaml");
    fs::create_dir_all(root).unwrap();
    fs::write(&path, serde_yaml::to_string(config).unwrap()).unwrap();
    path
}

fn options(root: &Path, config_path: &Path, run_id: &str) -> ArchiveOptions {
    ArchiveOptions {
        root: root.to_path_buf(),
        config_path: config_path.to_path_buf(),
        archive_root: PathBuf::from("artifacts/runtime_resets/fresh_research"),
        run_id: Some(run_id.to_owned()),
    }
}

#[test]
fn plan_uses_typed_config_and_expands_rotations_and_database_companions() {
    let root = fixture("inventory");
    let mut config = Config::default();
    config.alert.alpha_context_markouts_csv_path = "data/context.csv".into();
    config.settlement.database_path = "data/control.sqlite3".into();
    let config_path = write_config(&root, &config);
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/context.csv"), "header\nrow\n").unwrap();
    fs::write(root.join("data/context.csv.1.gz"), "rotation").unwrap();
    fs::write(root.join("data/context.csv.pending.json"), "[]").unwrap();
    fs::write(root.join("data/control.sqlite3"), "").unwrap();
    fs::write(root.join("data/control.sqlite3-wal"), "wal").unwrap();

    let plan = plan_generation(&options(&root, &config_path, "inventory")).unwrap();
    let names = plan
        .files
        .iter()
        .map(|file| file.source.as_str())
        .collect::<Vec<_>>();

    assert!(names.contains(&"data/context.csv"));
    assert!(names.contains(&"data/context.csv.1.gz"));
    assert!(names.contains(&"data/context.csv.pending.json"));
    assert!(names.contains(&"data/control.sqlite3"));
    assert!(names.contains(&"data/control.sqlite3-wal"));
    assert_eq!(plan.file_count, plan.files.len());
    assert_eq!(
        plan.total_bytes,
        plan.files.iter().map(|file| file.size).sum::<u64>()
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn archive_moves_generation_and_native_verifier_checks_every_member() {
    let root = fixture("success");
    let mut config = Config::default();
    config.alert.decision_log_path = "data/decisions.jsonl".into();
    config.settlement.database_path = "data/control.sqlite3".into();
    let config_path = write_config(&root, &config);
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/decisions.jsonl"), "{\"ok\":true}\n").unwrap();
    rusqlite::Connection::open(root.join("data/control.sqlite3")).unwrap();

    let result = archive_generation(&options(&root, &config_path, "success")).unwrap();

    assert_eq!(result.status, "verified");
    assert!(!root.join("data/decisions.jsonl").exists());
    assert!(result.tarball_path.exists());
    let verified = verify_archive(&result.archive_path).unwrap();
    assert_eq!(verified.file_count, result.file_count);
    assert_eq!(verified.tarball_sha256, result.tarball_sha256);
    let manifest = fs::read(result.archive_path.join("manifest.json")).unwrap();
    assert!(manifest.ends_with(b"}\n"));
    let checksum = fs::read(
        result
            .archive_path
            .join("research-generation.tar.gz.sha256"),
    )
    .unwrap();
    assert!(checksum.ends_with(b"\n"));
    assert!(!checksum.ends_with(b"\n\n"));

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn verifier_rejects_tarball_tampering() {
    let root = fixture("tamper");
    let mut config = Config::default();
    config.alert.decision_log_path = "data/decisions.jsonl".into();
    config.settlement.database_path = "data/control.sqlite3".into();
    let config_path = write_config(&root, &config);
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/decisions.jsonl"), "evidence").unwrap();
    rusqlite::Connection::open(root.join("data/control.sqlite3")).unwrap();
    let result = archive_generation(&options(&root, &config_path, "tamper")).unwrap();
    let mut bytes = fs::read(&result.tarball_path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    fs::write(&result.tarball_path, bytes).unwrap();

    assert!(
        verify_archive(&result.archive_path).is_err(),
        "tampered archive must not verify"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn archive_refuses_corrupt_sqlite_without_moving_anything() {
    let root = fixture("sqlite");
    let mut config = Config::default();
    config.alert.decision_log_path = "data/decisions.jsonl".into();
    config.settlement.database_path = "data/control.sqlite3".into();
    let config_path = write_config(&root, &config);
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(root.join("data/decisions.jsonl"), "keep me").unwrap();
    fs::write(root.join("data/control.sqlite3"), "not sqlite").unwrap();

    let error = archive_generation(&options(&root, &config_path, "corrupt"))
        .expect_err("corrupt SQLite must fail closed");

    assert!(error.to_string().contains("SQLite"));
    assert!(root.join("data/decisions.jsonl").exists());
    assert!(root.join("data/control.sqlite3").exists());
    assert!(
        !root
            .join("artifacts/runtime_resets/fresh_research/corrupt")
            .exists()
    );

    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn plan_rejects_configured_symlink_paths() {
    let root = fixture("symlink");
    let outside = fixture("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("samples.csv"), "secret").unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    std::os::unix::fs::symlink(outside.join("samples.csv"), root.join("data/samples.csv")).unwrap();
    let mut config = Config::default();
    config.ten_minute_pricing.samples_path = "data/samples.csv".into();
    let config_path = write_config(&root, &config);

    let error = plan_generation(&options(&root, &config_path, "symlink"))
        .expect_err("symlink source must be refused");

    assert!(error.to_string().contains("symlink"));
    fs::remove_dir_all(root).unwrap();
    fs::remove_dir_all(outside).unwrap();
}

#[cfg(unix)]
#[test]
fn plan_rejects_symlinked_archive_root() {
    let root = fixture("archive-root-symlink");
    let config_path = write_config(&root, &Config::default());
    fs::create_dir_all(root.join("artifacts/real-archive")).unwrap();
    std::os::unix::fs::symlink(
        root.join("artifacts/real-archive"),
        root.join("artifacts/archive-link"),
    )
    .unwrap();
    let mut options = options(&root, &config_path, "symlink-root");
    options.archive_root = PathBuf::from("artifacts/archive-link");

    let error =
        plan_generation(&options).expect_err("symlinked archive root must be refused explicitly");

    assert!(error.to_string().contains("symlink"));
    fs::remove_dir_all(root).unwrap();
}
