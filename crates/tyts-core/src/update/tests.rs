use super::*;
use serde_json::{Value, json};

fn release() -> Value {
    let asset = |suffix: &str, size: u64| {
        let name = format!("Tyts-RS-0.10.0-{suffix}");
        json!({
            "name": name, "size": size, "state": "uploaded",
            "browser_download_url": format!("{DOWNLOAD}/v.0.10.0/{name}"),
            "digest": format!("sha256:{}", "a".repeat(64))
        })
    };
    json!({
        "tag_name": "v.0.10.0", "draft": false, "prerelease": false,
        "assets": [asset("arm64.dmg", 30), asset("x64-setup.exe", 20)]
    })
}

fn pick(value: &Value, current: &str, mac: bool) -> Result<Option<Update>, DownloadError> {
    select(value.to_string().as_bytes(), current, mac)
}

#[test]
#[ignore = "asks the public GitHub API for release metadata"]
fn live_release_check() {
    let result = check_update().unwrap();
    println!("newer verified package listed: {}", result.is_some());
}

#[test]
fn compares_numbers_and_accepts_the_tag_prefixes() {
    for (tag, current, newer) in [
        ("v0.10.0", "0.9.9", true),
        ("0.3.0", "0.3.0", false),
        ("0.2.9", "0.3.0", false),
        ("1.0", "0.99.99", true),
        ("v.0.4.0", "0.3.0", true),
        ("v.0.3.0", "0.3.0", false),
    ] {
        assert_eq!(version(tag).unwrap() > version(current).unwrap(), newer);
    }
    for tag in [
        "",
        "v",
        "v..4.0",
        "1.2.3.4",
        "0.4.0-beta",
        "1.-2.3",
        "2.3/../5",
        "2.04.0",
    ] {
        assert_eq!(version(tag), None, "{tag}");
    }
}

#[test]
fn only_the_package_for_this_computer() {
    let r = release();
    let windows = pick(&r, "0.9.9", false).unwrap().unwrap();
    assert_eq!(windows.version, "0.10.0");
    assert_eq!(windows.file.size, 20);
    assert_eq!(windows.file.sha256, "a".repeat(64));
    assert_eq!(
        windows.file.url,
        format!("{DOWNLOAD}/v.0.10.0/Tyts-RS-0.10.0-x64-setup.exe")
    );
    assert_eq!(pick(&r, "0.1.0", true).unwrap().unwrap().file.size, 30);
    assert_eq!(pick(&r, "0.10.0", false), Ok(None));
    assert_eq!(pick(&r, "0.11.0", false), Ok(None));
}

#[test]
fn no_test_builds_or_unverified_files() {
    for flag in ["draft", "prerelease"] {
        let mut r = release();
        r[flag] = true.into();
        assert_eq!(pick(&r, "0.9.9", false), Ok(None));
    }
    for (key, value) in [
        ("digest", Value::Null),
        ("digest", json!("sha256:abcd")),
        ("digest", json!(format!("sha256:{}", "z".repeat(64)))),
        ("size", json!(0)),
        ("size", json!(u64::MAX)),
        ("state", json!("open")),
        ("name", json!("Tyts-Setup-0.10.0.exe")),
        ("name", json!("Tyts-RS-0.9.9-x64-setup.exe")),
        (
            "browser_download_url",
            json!("https://example.org/other.exe"),
        ),
    ] {
        let mut r = release();
        r["assets"][1][key] = value;
        assert_eq!(
            pick(&r, "0.9.9", false),
            Err(DownloadError::NotWhole),
            "{key}"
        );
    }
    assert!(select(b"{}", "0.1.0", false).is_err());
    assert!(select(b"{", "0.1.0", false).is_err());
}
