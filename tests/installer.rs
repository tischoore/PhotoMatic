//! The MSI installer (`installer/PhotoMatic.wxs`, built by `.github/workflows/release.yml`):
//! the crate version must be a valid MSI ProductVersion, and the package must keep its fixed
//! UpgradeCode, its MajorUpgrade element and its per-user scope, so that a newer MSI upgrades
//! the installed version in place.

use std::path::PathBuf;

/// The installer's UpgradeCode. Changing it would make a new MSI install side by side with the
/// old one instead of upgrading it, so it is pinned here.
const UPGRADE_CODE: &str = "FEE774C4-B641-4443-8070-E99C248034C0";

/// Checks that a Cargo version can be used as an MSI ProductVersion: exactly
/// `major.minor.patch`, with major and minor at most 255 and patch at most 65535, and no
/// pre-release or build suffix. Returns the version unchanged when valid.
fn msi_product_version(version: &str) -> Result<String, String> {
    let parts: Vec<&str> = version.split('.').collect();
    if parts.len() != 3 {
        return Err(format!("{version}: expected major.minor.patch"));
    }
    let limits = [("major", 255u32), ("minor", 255), ("patch", 65535)];
    for (part, (name, max)) in parts.iter().zip(limits) {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("{version}: {name} part '{part}' is not a plain number"));
        }
        let value: u32 = part
            .parse()
            .map_err(|_| format!("{version}: {name} part '{part}' is too large"))?;
        if value > max {
            return Err(format!("{version}: {name} part {value} exceeds the MSI limit {max}"));
        }
    }
    Ok(version.to_string())
}

fn wxs() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("installer").join("PhotoMatic.wxs");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

#[test]
fn accepts_valid_msi_versions() {
    for v in ["0.1.0", "1.2.3", "255.255.65535", "10.0.1"] {
        assert_eq!(msi_product_version(v), Ok(v.to_string()), "{v}");
    }
}

#[test]
fn rejects_invalid_msi_versions() {
    for v in ["1.2", "1.2.3.4", "256.0.0", "0.256.0", "0.0.65536", "1.2.3-beta", "1.2.3+build", "1..3", "", "a.b.c"] {
        assert!(msi_product_version(v).is_err(), "{v} should be rejected");
    }
}

#[test]
fn crate_version_is_a_valid_msi_version() {
    msi_product_version(env!("CARGO_PKG_VERSION")).unwrap();
}

#[test]
fn installer_keeps_its_upgrade_code() {
    assert!(
        wxs().contains(&format!("UpgradeCode=\"{UPGRADE_CODE}\"")),
        "installer/PhotoMatic.wxs must keep UpgradeCode {UPGRADE_CODE}"
    );
}

#[test]
fn installer_upgrades_in_place() {
    let wxs = wxs();
    assert!(wxs.contains("<MajorUpgrade"), "installer must contain a MajorUpgrade element");
    assert!(wxs.contains("DowngradeErrorMessage="), "installer must refuse downgrades");
}

#[test]
fn installer_is_per_user() {
    assert!(wxs().contains("Scope=\"perUser\""), "installer must install per user");
}

#[test]
fn installer_targets_local_app_data_programs() {
    // A pure per-user package does not redirect ProgramFilesFolder (it stays C:\Program Files,
    // which needs admin rights), so the install folder must be under LocalAppDataFolder.
    let wxs = wxs();
    assert!(wxs.contains("<StandardDirectory Id=\"LocalAppDataFolder\">"), "installer must install under %LOCALAPPDATA%");
    assert!(!wxs.contains("Id=\"ProgramFiles"), "a per-user installer must not target Program Files");
}
