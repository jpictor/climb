use std::{fs, path::PathBuf, process::Command};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_climb-weather-cli")
}

fn combined(output: std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap()
    )
}

#[test]
fn stdout_and_stderr_never_echo_untrusted_arguments() {
    let sentinels = [
        "47.0000,-122.0000",
        "2000-01-01T12:34:56Z",
        "SYNTHETIC_STATION_PRIVATE",
        "weather-cache/private-identity",
        "USER#SYNTHETIC_PRIVATE",
        "CLIMB#SYNTHETIC_PRIVATE",
        "https://unapproved.invalid/private",
    ];
    let mut command = Command::new(binary());
    command.arg("unknown");
    for sentinel in sentinels {
        command.arg(sentinel);
    }
    let text = combined(command.output().unwrap());
    for sentinel in sentinels {
        assert!(!text.contains(sentinel));
    }
    assert_eq!(text.trim(), r#"{"error":"unknown_command"}"#);
}

#[test]
fn successful_summaries_omit_coordinates_times_station_and_cache_identity() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(".tmp")
        .join(format!("cli-privacy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let request = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/contracts/acquisition-request-v1.json");
    let output = Command::new(binary())
        .args(["key", "--request"])
        .arg(request)
        .args(["--json"])
        .arg(root.join("key.json"))
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = combined(output);
    assert_eq!(text.trim(), "key complete");
    for forbidden in [
        "weather-cache",
        "T00:",
        "station",
        "latitude",
        "longitude",
        "http",
        "USER#",
        "CLIMB#",
    ] {
        assert!(!text.contains(forbidden));
    }
}
