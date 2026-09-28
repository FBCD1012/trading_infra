use flate2::read::GzDecoder;
use std::{
    fs,
    io::Read,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "trading-system-repository-hygiene-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create test directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn bounded_log_helper() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/lib/bounded_log.sh")
}

fn duplicate_audit_script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/audit_artifact_duplicates.sh")
}

fn run_rotation(path: &Path, max_bytes: &str, retention: &str) -> Output {
    Command::new("bash")
        .args([
            "-c",
            "source \"$1\"; rotate_bounded_log \"$2\" \"$3\" \"$4\"",
            "repository-hygiene-test",
        ])
        .arg(bounded_log_helper())
        .arg(path)
        .arg(max_bytes)
        .arg(retention)
        .output()
        .expect("run bounded log helper")
}

fn archive(path: &Path, index: usize) -> PathBuf {
    PathBuf::from(format!("{}.{}.gz", path.display(), index))
}

fn read_gzip(path: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    GzDecoder::new(fs::File::open(path).expect("open gzip"))
        .read_to_end(&mut bytes)
        .expect("decode gzip");
    bytes
}

#[test]
fn bounded_log_missing_and_below_threshold_are_untouched() {
    let root = TestDir::new("bounded-noop");
    let missing = root.path().join("missing.log");
    assert!(run_rotation(&missing, "4", "2").status.success());
    assert!(!missing.exists());

    let small = root.path().join("small.log");
    fs::write(&small, b"abc").unwrap();
    assert!(run_rotation(&small, "4", "2").status.success());
    assert_eq!(fs::read(&small).unwrap(), b"abc");
    assert!(!archive(&small, 1).exists());
}

#[test]
fn bounded_log_rotates_at_threshold_and_handles_spaces() {
    let root = TestDir::new("bounded-spaces");
    let log = root.path().join("legacy liquidity output.log");
    let original = b"exactly-four";
    fs::write(&log, original).unwrap();

    let output = run_rotation(&log, &original.len().to_string(), "3");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!log.exists());
    assert_eq!(read_gzip(&archive(&log, 1)), original);
}

#[test]
fn bounded_log_keeps_newest_archives_with_fixed_retention() {
    let root = TestDir::new("bounded-retention");
    let log = root.path().join("runtime.log");

    for contents in [b"first".as_slice(), b"second", b"third"] {
        fs::write(&log, contents).unwrap();
        let output = run_rotation(&log, "1", "2");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    assert_eq!(read_gzip(&archive(&log, 1)), b"third");
    assert_eq!(read_gzip(&archive(&log, 2)), b"second");
    assert!(!archive(&log, 3).exists());
}

#[test]
fn bounded_log_rejects_invalid_limits_symlinks_and_directories() {
    let root = TestDir::new("bounded-invalid");
    let log = root.path().join("runtime.log");
    fs::write(&log, b"unchanged").unwrap();

    assert!(!run_rotation(&log, "0", "2").status.success());
    assert!(!run_rotation(&log, "1", "0").status.success());
    assert_eq!(fs::read(&log).unwrap(), b"unchanged");

    let link = root.path().join("runtime-link.log");
    symlink(&log, &link).unwrap();
    assert!(!run_rotation(&link, "1", "2").status.success());
    assert_eq!(fs::read(&log).unwrap(), b"unchanged");

    let directory = root.path().join("runtime-dir.log");
    fs::create_dir(&directory).unwrap();
    assert!(!run_rotation(&directory, "1", "2").status.success());
}

#[test]
fn joint_launcher_rotates_only_before_starting_owned_liquidity() {
    let launcher = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/start_ten_minute_joint_live.sh"),
    )
    .unwrap();
    assert!(launcher.contains("scripts/lib/bounded_log.sh"));
    assert!(launcher.contains("LIQUIDITY_TEXT_LOG_MAX_BYTES"));
    assert!(launcher.contains("LIQUIDITY_TEXT_LOG_RETENTION"));

    let start = launcher.find("start_liquidity() {").unwrap();
    let end = launcher[start..].find("\n}").unwrap() + start;
    let function = &launcher[start..=end];
    let reuse = function.find("if health_ready; then").unwrap();
    let rotation = function.find("rotate_bounded_log").unwrap();
    let launch = function.find("liquidity-serve").unwrap();
    assert!(reuse < rotation && rotation < launch);
}

fn run_duplicate_audit(root: &Path, output: &Path, include_active: bool) -> Output {
    let mut command = Command::new("bash");
    command
        .arg(duplicate_audit_script())
        .args(["--root", root.to_str().unwrap()])
        .args(["--output", output.to_str().unwrap()])
        .args(["--min-bytes", "4"]);
    if include_active {
        command.arg("--include-active");
    }
    command.output().expect("run duplicate audit")
}

#[test]
fn duplicate_audit_hashes_contents_orders_rows_and_excludes_active_roots() {
    let root = TestDir::new("duplicate-audit");
    let artifacts = root.path().join("artifacts with spaces");
    for directory in [
        "a",
        "b",
        "c",
        "different",
        "small",
        "market_tape_v1",
        "runtime_resets",
        "archived_worktrees",
        "data_quality",
    ] {
        fs::create_dir_all(artifacts.join(directory)).unwrap();
    }

    let payload = b"identical research payload";
    let canonical = artifacts.join("a/source.bin");
    let duplicate_one = artifacts.join("b/duplicate one.bin");
    let duplicate_two = artifacts.join("c/duplicate two.bin");
    fs::write(&canonical, payload).unwrap();
    fs::write(&duplicate_one, payload).unwrap();
    fs::write(&duplicate_two, payload).unwrap();
    fs::write(
        artifacts.join("different/same-size.bin"),
        vec![b'x'; payload.len()],
    )
    .unwrap();
    fs::write(artifacts.join("small/ignored.bin"), b"abc").unwrap();
    for path in [
        "market_tape_v1/active.bin",
        "runtime_resets/recovery.bin",
        "archived_worktrees/snapshot.bin",
        "data_quality/prior.bin",
    ] {
        fs::write(artifacts.join(path), payload).unwrap();
    }

    let before = [
        fs::read(&canonical).unwrap(),
        fs::read(&duplicate_one).unwrap(),
        fs::read(&duplicate_two).unwrap(),
    ];
    let report = artifacts.join("data_quality/duplicates.tsv");
    let first = run_duplicate_audit(&artifacts, &report, false);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first_bytes = fs::read(&report).unwrap();
    let first_text = String::from_utf8(first_bytes.clone()).unwrap();
    let rows = first_text.lines().collect::<Vec<_>>();
    assert_eq!(
        rows[0],
        "sha256\tsize_bytes\tcanonical_path\tduplicate_path\treclaimable_bytes"
    );
    assert_eq!(rows.len(), 3);
    assert!(rows[1].contains(canonical.to_str().unwrap()));
    assert!(rows[1].contains(duplicate_one.to_str().unwrap()));
    assert!(rows[2].contains(canonical.to_str().unwrap()));
    assert!(rows[2].contains(duplicate_two.to_str().unwrap()));
    assert!(!first_text.contains("same-size.bin"));
    assert!(!first_text.contains("market_tape_v1"));
    assert!(!first_text.contains("runtime_resets"));
    assert!(!first_text.contains("archived_worktrees"));
    assert!(!first_text.contains("prior.bin"));

    let second = run_duplicate_audit(&artifacts, &report, false);
    assert!(second.status.success());
    assert_eq!(fs::read(&report).unwrap(), first_bytes);
    assert_eq!(
        [
            fs::read(&canonical).unwrap(),
            fs::read(&duplicate_one).unwrap(),
            fs::read(&duplicate_two).unwrap(),
        ],
        before
    );

    let included_report = artifacts.join("data_quality/duplicates-with-active.tsv");
    let included = run_duplicate_audit(&artifacts, &included_report, true);
    assert!(
        included.status.success(),
        "{}",
        String::from_utf8_lossy(&included.stderr)
    );
    let included_text = fs::read_to_string(included_report).unwrap();
    assert!(included_text.contains("market_tape_v1/active.bin"));
    assert!(included_text.contains("runtime_resets/recovery.bin"));
    assert!(included_text.contains("archived_worktrees/snapshot.bin"));
    assert!(included_text.contains("data_quality/prior.bin"));
}
