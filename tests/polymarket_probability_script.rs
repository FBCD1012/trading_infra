use std::{fs, process::Command};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[test]
fn polymarket_probability_script_exposes_public_collector_options() {
    let output = Command::new("bash")
        .args(["scripts/start_polymarket_probability.sh", "--help"])
        .output()
        .expect("run script help");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 help");
    assert!(stdout.contains("POLYMARKET_ASSET_IDS"));
    assert!(stdout.contains("--asset-id"));
    assert!(stdout.contains("--output"));

    let script = fs::read_to_string("scripts/start_polymarket_probability.sh")
        .expect("read Polymarket collector script");
    assert!(script.contains("polymarket-probability"));
    assert!(!script.contains("apiKey"));
}

#[test]
fn polymarket_probability_script_allows_empty_asset_override_on_bash_3() {
    let root = std::env::temp_dir().join(format!(
        "polymarket-script-empty-assets-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos()
    ));
    fs::create_dir_all(&root).expect("create fake bin directory");
    let fake_cargo = root.join("cargo");
    fs::write(
        &fake_cargo,
        "#!/usr/bin/env bash\nprintf 'fake-cargo %s\\n' \"$*\"\n",
    )
    .expect("write fake cargo");
    #[cfg(unix)]
    fs::set_permissions(&fake_cargo, fs::Permissions::from_mode(0o755))
        .expect("make fake cargo executable");
    let fake_binary = root.join("trading_system");
    fs::write(
        &fake_binary,
        "#!/usr/bin/env bash\nprintf 'fake-binary %s\\n' \"$*\"\n",
    )
    .expect("write fake trading_system binary");
    #[cfg(unix)]
    fs::set_permissions(&fake_binary, fs::Permissions::from_mode(0o755))
        .expect("make fake trading_system binary executable");
    let path = format!(
        "{}:{}",
        root.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let output = Command::new("bash")
        .args([
            "scripts/start_polymarket_probability.sh",
            "--config",
            "config.yaml",
        ])
        .env("PATH", path)
        .env("NO_COLOR", "1")
        .env("TRADING_SYSTEM_BIN_PATH", &fake_binary)
        .env_remove("POLYMARKET_ASSET_IDS")
        .output()
        .expect("run collector launcher with empty override");

    assert!(
        output.status.success(),
        "launcher failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("launcher stdout UTF-8");
    assert!(stdout.contains("POLYMARKET"));
    assert!(stdout.contains("token config"));
    assert!(stdout.contains("fake-binary polymarket-probability --config config.yaml"));
    assert!(!stdout.contains("fake-cargo"));
    assert!(!stdout.contains("--asset-id"));
    fs::remove_dir_all(root).expect("remove fake bin directory");
}
