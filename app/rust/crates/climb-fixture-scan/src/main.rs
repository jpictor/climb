#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process,
};

const MAX_PUBLIC_BINARY_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Serialize)]
struct Finding {
    file: String,
    path: String,
    rule: String,
}

#[derive(Debug, Serialize)]
struct Report {
    clean: bool,
    files_scanned: usize,
    public_binary_bytes: u64,
    findings: Vec<Finding>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PublicFixtureManifest {
    schema: u8,
    fixtures: Vec<PublicBinaryFixture>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct PublicBinaryFixture {
    path: String,
    bytes: u64,
    sha256: String,
    source: String,
    license: String,
    identity: String,
    scope: String,
    route_derived: bool,
    variables: Vec<String>,
}

fn arguments() -> Result<(PathBuf, PathBuf), String> {
    let mut root = None;
    let mut report = None;
    let mut args = env::args().skip(1);
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--root" => root = args.next().map(PathBuf::from),
            "--report" => report = args.next().map(PathBuf::from),
            _ => return Err(format!("unknown argument: {argument}")),
        }
    }
    Ok((
        root.ok_or_else(|| "--root is required".to_owned())?,
        report.ok_or_else(|| "--report is required".to_owned())?,
    ))
}

fn collect_files(root: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        fs::read_dir(root).map_err(|error| format!("cannot read fixture root: {error}"))?;
    for entry in entries {
        let path = entry
            .map_err(|error| format!("cannot read fixture entry: {error}"))?
            .path();
        if path.is_dir() {
            collect_files(&path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

fn finding(findings: &mut Vec<Finding>, file: &Path, path: &str, rule: &str) {
    findings.push(Finding {
        file: file.display().to_string(),
        path: path.to_owned(),
        rule: rule.to_owned(),
    });
}

fn is_reserved_synthetic(value: &str) -> bool {
    value.contains("SYNTHETIC")
        || value == "0000000000000000"
        || value == "USER#SYNTHETIC_SUB"
        || value == "CLIMB#0000000000000000"
}

fn opaque_identifier(value: &str) -> bool {
    let bytes = value.as_bytes();
    let uuid = bytes.len() == 36
        && [8, 13, 18, 23].iter().all(|index| bytes[*index] == b'-')
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| [8, 13, 18, 23].contains(&index) || byte.is_ascii_hexdigit());
    let opaque_hex = bytes.len() >= 16 && bytes.iter().all(u8::is_ascii_hexdigit);
    (uuid || opaque_hex) && !is_reserved_synthetic(value)
}

fn looks_like_real_identifier(value: &str) -> bool {
    if is_reserved_synthetic(value) {
        return false;
    }
    opaque_identifier(value) || value.split(['#', '/']).any(opaque_identifier)
}

fn scan_value(
    value: &Value,
    file: &Path,
    path: &str,
    in_acquisition: bool,
    findings: &mut Vec<Finding>,
) {
    match value {
        Value::Object(object) => {
            let acquisition = in_acquisition
                || (object.contains_key("provider")
                    && object.contains_key("product")
                    && object.contains_key("fixed_region"));
            for (key, child) in object {
                let child_path = format!("{path}/{key}");
                let normalized = key.to_ascii_lowercase().replace('-', "_");
                if matches!(
                    normalized.as_str(),
                    "lat"
                        | "latitude"
                        | "lon"
                        | "lng"
                        | "longitude"
                        | "coordinates"
                        | "bbox"
                        | "geometry"
                ) {
                    finding(findings, file, &child_path, "private_coordinate");
                }
                if acquisition
                    && matches!(
                        normalized.as_str(),
                        "user"
                            | "user_id"
                            | "climb"
                            | "climb_id"
                            | "route"
                            | "route_id"
                            | "station"
                            | "station_id"
                            | "url"
                    )
                {
                    finding(findings, file, &child_path, "route_derived_acquisition");
                }
                if matches!(
                    normalized.as_str(),
                    "access_key"
                        | "secret_key"
                        | "password"
                        | "credential"
                        | "authorization"
                        | "signed_url"
                ) {
                    finding(findings, file, &child_path, "secret_like_key");
                }
                if matches!(normalized.as_str(), "sub" | "user" | "user_id" | "climb_id")
                    && let Some(text) = child.as_str()
                    && !is_reserved_synthetic(text)
                {
                    finding(findings, file, &child_path, "real_identifier");
                }
                if matches!(
                    normalized.as_str(),
                    "label" | "route_name" | "filename" | "notes"
                ) && let Some(text) = child.as_str()
                    && !is_reserved_synthetic(text)
                {
                    finding(findings, file, &child_path, "private_route_or_text");
                }
                let checksum_value = matches!(normalized.as_str(), "sha256" | "checksum");
                scan_value_with_checksum(
                    child,
                    file,
                    &child_path,
                    acquisition,
                    checksum_value,
                    findings,
                );
            }
        }
        Value::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                scan_value(
                    child,
                    file,
                    &format!("{path}/{index}"),
                    in_acquisition,
                    findings,
                );
            }
        }
        Value::String(text) => scan_text(text, file, path, in_acquisition, false, findings),
        _ => {}
    }
}

fn scan_value_with_checksum(
    value: &Value,
    file: &Path,
    path: &str,
    in_acquisition: bool,
    checksum_value: bool,
    findings: &mut Vec<Finding>,
) {
    if let Value::String(text) = value {
        scan_text(text, file, path, in_acquisition, checksum_value, findings);
    } else {
        scan_value(value, file, path, in_acquisition, findings);
    }
}

fn scan_text(
    text: &str,
    file: &Path,
    path: &str,
    in_acquisition: bool,
    checksum_value: bool,
    findings: &mut Vec<Finding>,
) {
    let lowercase = text.to_ascii_lowercase();
    if text.contains('@') {
        finding(findings, file, path, "email_address");
    }
    if lowercase.contains("x-amz-signature=") || lowercase.contains("x-amz-credential=") {
        finding(findings, file, path, "signed_url");
    }
    if text.contains("../") || text.contains("..\\") {
        finding(findings, file, path, "path_traversal");
    }
    if !checksum_value && looks_like_real_identifier(text) {
        finding(findings, file, path, "real_identifier");
    }
    let trimmed = text.trim();
    if (trimmed.starts_with('{') || trimmed.starts_with('['))
        && let Ok(embedded) = serde_json::from_str::<Value>(trimmed)
    {
        scan_value(
            &embedded,
            file,
            &format!("{path}/$embedded"),
            in_acquisition,
            findings,
        );
    }
}

fn relative_path(root: &Path, file: &Path) -> Result<String, String> {
    file.strip_prefix(root)
        .map_err(|_| "fixture escaped scan root".to_owned())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
}

fn load_public_manifests(
    root: &Path,
    files: &[PathBuf],
) -> Result<BTreeMap<String, PublicBinaryFixture>, String> {
    let mut records = BTreeMap::new();
    for file in files.iter().filter(|path| {
        path.file_name().and_then(|name| name.to_str()) == Some("public-fixture-manifest.json")
    }) {
        let bytes =
            fs::read(file).map_err(|error| format!("cannot read fixture manifest: {error}"))?;
        let manifest: PublicFixtureManifest = serde_json::from_slice(&bytes)
            .map_err(|error| format!("invalid public fixture manifest: {error}"))?;
        if manifest.schema != 1 {
            return Err("unsupported public fixture manifest schema".to_owned());
        }
        for record in manifest.fixtures {
            if records.insert(record.path.clone(), record).is_some() {
                return Err("duplicate public fixture manifest path".to_owned());
            }
        }
    }
    for path in records.keys() {
        let joined = root.join(path);
        if !joined.starts_with(root) {
            return Err("public fixture manifest path escaped root".to_owned());
        }
    }
    Ok(records)
}

fn scan_binary(
    root: &Path,
    file: &Path,
    manifests: &BTreeMap<String, PublicBinaryFixture>,
    used: &mut BTreeSet<String>,
    findings: &mut Vec<Finding>,
) -> Result<u64, String> {
    let path = relative_path(root, file)?;
    let Some(record) = manifests.get(&path) else {
        finding(findings, file, "/", "unmanifested_binary_or_text_fixture");
        return Ok(0);
    };
    used.insert(path);
    let bytes = fs::read(file).map_err(|error| format!("cannot read binary fixture: {error}"))?;
    let actual_sha256 = format!("{:x}", Sha256::digest(&bytes));
    if record.bytes != bytes.len() as u64 {
        finding(
            findings,
            file,
            "/bytes",
            "public_fixture_byte_count_mismatch",
        );
    }
    if record.sha256 != actual_sha256 {
        finding(
            findings,
            file,
            "/sha256",
            "public_fixture_checksum_mismatch",
        );
    }
    if !record
        .source
        .starts_with("https://noaa-hrrr-bdp-pds.s3.amazonaws.com/")
    {
        finding(
            findings,
            file,
            "/source",
            "public_fixture_source_not_allowlisted",
        );
    }
    if record.license.trim().is_empty()
        || record.identity.trim().is_empty()
        || record.variables.is_empty()
    {
        finding(findings, file, "/", "public_fixture_metadata_incomplete");
    }
    let scope = record.scope.to_ascii_lowercase();
    if record.route_derived || !scope.contains("full-conus") || !scope.contains("complete") {
        finding(
            findings,
            file,
            "/scope",
            "route_derived_or_incomplete_public_fixture",
        );
    }
    Ok(bytes.len() as u64)
}

fn run() -> Result<bool, String> {
    let (root, report_path) = arguments()?;
    let mut files = Vec::new();
    collect_files(&root, &mut files)?;
    files.sort();
    let manifests = load_public_manifests(&root, &files)?;
    let mut used_manifests = BTreeSet::new();
    let mut findings = Vec::new();
    let mut public_binary_bytes = 0_u64;
    for file in &files {
        if file.extension().and_then(|extension| extension.to_str()) == Some("json") {
            let bytes = fs::read(file).map_err(|error| format!("cannot read fixture: {error}"))?;
            let value: Value = serde_json::from_slice(&bytes)
                .map_err(|error| format!("invalid JSON fixture {}: {error}", file.display()))?;
            scan_value(&value, file, "", false, &mut findings);
        } else {
            public_binary_bytes = public_binary_bytes.saturating_add(scan_binary(
                &root,
                file,
                &manifests,
                &mut used_manifests,
                &mut findings,
            )?);
        }
    }
    if public_binary_bytes >= MAX_PUBLIC_BINARY_BYTES {
        finding(
            &mut findings,
            &root,
            "/",
            "public_binary_fixture_total_not_under_8_mib",
        );
    }
    for path in manifests
        .keys()
        .filter(|path| !used_manifests.contains(*path))
    {
        finding(
            &mut findings,
            &root.join(path),
            "/",
            "manifested_public_fixture_missing",
        );
    }
    let clean = findings.is_empty();
    let report = Report {
        clean,
        files_scanned: files.len(),
        public_binary_bytes,
        findings,
    };
    if let Some(parent) = report_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create report directory: {error}"))?;
    }
    let encoded = serde_json::to_vec_pretty(&report)
        .map_err(|error| format!("cannot serialize scan report: {error}"))?;
    fs::write(&report_path, encoded)
        .map_err(|error| format!("cannot write scan report: {error}"))?;
    Ok(clean)
}

fn main() {
    match run() {
        Ok(true) => {}
        Ok(false) => process::exit(1),
        Err(error) => {
            eprintln!("fixture scan failed: {error}");
            process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_reserved_synthetic, looks_like_real_identifier, opaque_identifier};

    #[test]
    fn reserved_synthetic_identifiers_are_allowed() {
        assert!(is_reserved_synthetic("USER#SYNTHETIC_SUB"));
        assert!(!looks_like_real_identifier("USER#SYNTHETIC_SUB"));
        assert!(!looks_like_real_identifier("0000000000000000"));
    }

    #[test]
    fn opaque_real_identifiers_are_detected() {
        assert!(opaque_identifier("0123456789abcdef0123456789abcdef"));
        assert!(looks_like_real_identifier(
            "USER#0123456789abcdef0123456789abcdef"
        ));
    }
}
