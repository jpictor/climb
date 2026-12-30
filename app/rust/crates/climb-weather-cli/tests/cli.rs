use std::{fs, path::PathBuf, process::Command};

fn root(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(".tmp")
        .join(format!("cli-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_climb-weather-cli")
}

#[test]
fn plan_and_key_use_typed_local_request_files_without_network() {
    let root = root("plan-key");
    let request = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/contracts/acquisition-request-v1.json");
    let plan = root.join("plan.json");
    let status = Command::new(binary())
        .args(["plan", "--request"])
        .arg(&request)
        .args(["--json"])
        .arg(&plan)
        .status()
        .unwrap();
    assert!(status.success());
    let document: serde_json::Value = serde_json::from_slice(&fs::read(&plan).unwrap()).unwrap();
    assert_eq!(document["schema"], 1);
    assert_eq!(document["object_count"], 1);
    let key = root.join("key.json");
    assert!(
        Command::new(binary())
            .args(["key", "--request"])
            .arg(&request)
            .args(["--json"])
            .arg(&key)
            .status()
            .unwrap()
            .success()
    );
    assert!(serde_json::from_slice::<serde_json::Value>(&fs::read(key).unwrap()).unwrap()["cache_identity"].as_str().unwrap().starts_with("weather-cache/"));
}

#[test]
fn validate_normalize_and_segment_write_only_beneath_output_roots() {
    let root = root("normalize-segment");
    let observations = root.join("observations.json");
    fs::write(&observations, r#"{"observations":[{"station_id":"SYNTHETIC_STATION","timezone":"+00:00","element":"TOBS","local_time":"2000-01-01T00:00:00","fold":null,"value":32.0,"unit":"degF","qc":"A"}]}"#).unwrap();
    let validation = root.join("validation.json");
    assert!(
        Command::new(binary())
            .args(["validate", "--kind", "awdb-observations", "--input"])
            .arg(&observations)
            .args(["--json"])
            .arg(&validation)
            .status()
            .unwrap()
            .success()
    );
    let normalized = root.join("normalized");
    assert!(
        Command::new(binary())
            .args(["normalize-awdb", "--input"])
            .arg(&observations)
            .args(["--output-root"])
            .arg(&normalized)
            .status()
            .unwrap()
            .success()
    );
    assert!(normalized.join("awdb-v1.json").is_file());

    let segment_input = root.join("segment.json");
    fs::write(&segment_input, SEGMENT_INPUT).unwrap();
    let segmented = root.join("segmented");
    assert!(
        Command::new(binary())
            .args(["segment", "--input"])
            .arg(&segment_input)
            .args(["--output-root"])
            .arg(&segmented)
            .status()
            .unwrap()
            .success()
    );
    let snapshot = fs::read_to_string(segmented.join("weather-snapshot-v1.json")).unwrap();
    assert!(snapshot.contains("surface_snow"));
    assert!(!snapshot.contains("travel_mode"));
}

const SEGMENT_INPUT: &str = r#"{"version":1,"generated_at":"2000-01-01T00:00:00Z","track":[{"start_epoch_s":0,"end_epoch_s":60,"start_distance_m":0.0,"end_distance_m":10.0,"hrrr_cell_distance_m":0.0,"hrrr_elevation_mismatch_m":0.0,"snodas_cell_distance_m":0.0,"station_distance_m":null,"station_elevation_mismatch_m":null,"filled":false,"gap_before":false,"pass":0,"hrrr_cell_id":1,"snodas_cell_id":1,"station_key":null,"station_selection":"not_attempted"}],"sources":{"cells":{"1":{"temperature":{"unit":"kelvin","samples":[{"epoch_s":0,"value":273.15},{"epoch_s":3600,"value":273.15}]},"wind_u_mps":[{"epoch_s":0,"value":2.0},{"epoch_s":3600,"value":2.0}],"wind_v_mps":[{"epoch_s":0,"value":0.0},{"epoch_s":3600,"value":0.0}],"precipitation":[{"start_epoch_s":0,"end_epoch_s":3600,"amount_mm":0.0,"flags":{"rain":false,"snow":false,"ice_pellets":false,"freezing_rain":false}}],"hrrr_snow_depth":{"unit":"metres","samples":[{"epoch_s":0,"value":0.02},{"epoch_s":3600,"value":0.02}]}}},"snodas_cells":{"1":{"unit":"metres","samples":[{"epoch_s":0,"value":0.02}]}},"stations":{},"provenance":{"weather_build":"SYNTHETIC_WEATHER_BUILD","hrrr":{"product":"HRRR","source_version":"SYNTHETIC_V1","source_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","normalized_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","native_valid_from":"2000-01-01T00:00:00Z","native_valid_to":"2000-01-02T00:00:00Z","spatial_resolution_m":3000.0,"temporal_resolution_s":3600,"cache_object":"SYNTHETIC_HRRR_OBJECT","source_url":"SYNTHETIC_HRRR_SOURCE","limitations":["synthetic model"]},"snodas":{"product":"SNODAS","source_version":"SYNTHETIC_V1","source_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","normalized_sha256":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","native_valid_from":"2000-01-01T00:00:00Z","native_valid_to":"2000-01-02T00:00:00Z","spatial_resolution_m":1000.0,"temporal_resolution_s":86400,"cache_object":"SYNTHETIC_SNODAS_OBJECT","source_url":"SYNTHETIC_SNODAS_SOURCE","limitations":["synthetic analysis"]},"awdb":null}}}"#;
#[test]
fn extreme_segment_epochs_fail_with_invalid_segment_input() {
    let root = root("segment-extremes");
    for (start, end) in [
        (i64::MIN, i64::MAX),
        (i64::MIN, 0),
        (0, i64::MAX),
        (i64::MAX - 1, i64::MAX),
    ] {
        let input = root.join("segment-extreme.json");
        fs::write(
            &input,
            SEGMENT_INPUT.replace(
                r#""track":[{"start_epoch_s":0,"end_epoch_s":60"#,
                &format!(r#""track":[{{"start_epoch_s":{start},"end_epoch_s":{end}"#),
            ),
        )
        .unwrap();
        let output = Command::new(binary())
            .args(["segment", "--input"])
            .arg(&input)
            .args(["--output-root"])
            .arg(root.join("out"))
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            r#"{"error":"invalid_segment_input"}"#
        );
        assert!(!root.join("out").join("weather-snapshot-v1.json").exists());
    }
    let input = root.join("segment-sample-extreme.json");
    fs::write(
        &input,
        SEGMENT_INPUT.replace(
            r#""samples":[{"epoch_s":0,"value":273.15}"#,
            r#""samples":[{"epoch_s":-9223372036854775808,"value":273.15}"#,
        ),
    )
    .unwrap();
    let output = Command::new(binary())
        .args(["segment", "--input"])
        .arg(&input)
        .args(["--output-root"])
        .arg(root.join("out"))
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        r#"{"error":"invalid_segment_input"}"#
    );
}

#[test]
fn traversal_output_and_corrupt_inputs_fail_without_panicking() {
    let root = root("failures");
    let observations = root.join("observations.json");
    fs::write(&observations, r#"{"observations":[]}"#).unwrap();
    let outside =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../../outside-rust-weather-test");
    let output = Command::new(binary())
        .args(["normalize-awdb", "--input"])
        .arg(&observations)
        .args(["--output-root"])
        .arg(&outside)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        r#"{"error":"unsafe_output"}"#
    );
    assert!(!outside.exists());

    let corrupt = root.join("corrupt.bin");
    fs::write(&corrupt, b"not an archive").unwrap();
    let report = root.join("report.json");
    let output = Command::new(binary())
        .args(["validate", "--kind", "snodas", "--input"])
        .arg(&corrupt)
        .args(["--json"])
        .arg(&report)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        r#"{"error":"decode_failed"}"#
    );
}

#[cfg(unix)]
#[test]
fn symlinked_output_root_is_rejected_without_touching_target() {
    use std::os::unix::fs::symlink;

    let root = root("symlink");
    let target = root.join("target");
    fs::create_dir_all(&target).unwrap();
    let link = root.join("linked-root");
    symlink(&target, &link).unwrap();
    let observations = root.join("observations.json");
    fs::write(&observations, r#"{"observations":[]}"#).unwrap();
    let output = Command::new(binary())
        .args(["normalize-awdb", "--input"])
        .arg(&observations)
        .args(["--output-root"])
        .arg(&link)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        String::from_utf8(output.stderr).unwrap().trim(),
        r#"{"error":"unsafe_output"}"#
    );
    assert!(fs::read_dir(target).unwrap().next().is_none());
}

#[test]
fn every_declared_command_has_an_offline_parser_path() {
    for command in [
        "plan",
        "key",
        "validate",
        "normalize-snodas",
        "normalize-awdb",
        "inspect-hrrr",
        "segment",
        "benchmark-snodas",
    ] {
        let output = Command::new(binary()).arg(command).output().unwrap();
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8(output.stderr).unwrap().trim(),
            r#"{"error":"missing_argument"}"#
        );
    }
}
