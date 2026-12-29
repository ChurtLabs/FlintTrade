//! What a GitHub release offers.

use semver::Version;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::machine::Package;

/// A release's answer from GitHub, as far as it is used.
#[derive(Debug, Deserialize)]
pub(crate) struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    html_url: String,
    assets: Vec<Asset>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Asset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
}

/// A newer version on GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    /// Its version, without the `v`.
    pub version: String,
    /// Its page, with what changed.
    pub page: String,
    /// The installer's size in bytes.
    pub size: u64,
    /// When FlintTrade last looked, in seconds since 1970.
    #[serde(with = "time::serde::timestamp")]
    pub seen: OffsetDateTime,
}

/// The files one version needs: its installer and the proof.
pub(crate) struct Files {
    pub version: String,
    pub page: String,
    pub installer: Asset,
    pub proof: Asset,
}

impl Release {
    /// This release's files for `package`. `None` when it has none, or is a
    /// draft or not tagged with a version.
    pub fn files(&self, package: Package) -> Option<Files> {
        let version = self.tag_name.strip_prefix('v')?;
        Version::parse(version).ok()?;
        if self.draft {
            return None;
        }
        let named = |name: String| self.assets.iter().find(|asset| asset.name == name).cloned();
        Some(Files {
            version: version.to_owned(),
            page: self.html_url.clone(),
            installer: named(installer_name(version, package))?,
            proof: named(proof_name(version))?,
        })
    }
}

/// The newest release that has files for `package` and is later than `running`.
///
/// GitHub's own "latest" leaves out what it marks as a pre-release, which is
/// every FlintTrade release so far, so the version decides instead: a trial
/// version such as `0.3.0-rc.1` is only for someone who already runs one.
pub(crate) fn newest(releases: &[Release], package: Package, running: &str) -> Option<Files> {
    let running = Version::parse(running).ok()?;
    releases
        .iter()
        .filter_map(|release| release.files(package))
        .filter_map(|files| Some((Version::parse(&files.version).ok()?, files)))
        .filter(|(version, _)| {
            *version > running && (version.pre.is_empty() || !running.pre.is_empty())
        })
        .max_by(|(a, _), (b, _)| a.cmp(b))
        .map(|(_, files)| files)
}

/// The installer's name, as `scripts/build-desk-installers.py` gives it.
pub(crate) fn installer_name(version: &str, package: Package) -> String {
    let kind = match package {
        Package::AppImage => "linux-x64.AppImage",
        Package::Deb => "linux-x64.deb",
        Package::Windows => "win-x64-setup.exe",
        Package::Mac if cfg!(target_arch = "aarch64") => "mac-arm64.dmg",
        Package::Mac => "mac-x64.dmg",
    };
    format!("FlintTrade-Desk-{version}-{kind}")
}

/// The proof's name. One proof covers all of a version's installers.
pub(crate) fn proof_name(version: &str) -> String {
    format!("FlintTrade-Desk-{version}.sigstore.json")
}

/// Whether `found` is a later version than `running`.
pub(crate) fn is_newer(found: &str, running: &str) -> bool {
    match (Version::parse(found), Version::parse(running)) {
        (Ok(found), Ok(running)) => found > running,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, names: &[&str]) -> Release {
        let assets: Vec<_> = names
            .iter()
            .map(|name| serde_json::json!({"name": name, "size": 7, "browser_download_url": ""}))
            .collect();
        serde_json::from_value(serde_json::json!({"tag_name": tag, "assets": assets}))
            .expect("release")
    }

    #[test]
    fn only_a_later_version_counts() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(is_newer("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(!is_newer("soon", "0.2.0"));
    }

    #[test]
    fn the_highest_version_wins_and_trials_are_for_those_who_run_one() {
        let of = |version: &str| {
            let deb = installer_name(version, Package::Deb);
            release(&format!("v{version}"), &[&deb, &proof_name(version)])
        };
        let all = [of("0.2.1"), of("0.10.0"), of("0.11.0-rc.1"), of("0.9.0")];
        let pick = |running| newest(&all, Package::Deb, running).map(|files| files.version);
        assert_eq!(pick("0.2.1").as_deref(), Some("0.10.0"));
        assert_eq!(pick("0.10.0-rc.2").as_deref(), Some("0.11.0-rc.1"));
        assert_eq!(pick("0.10.0"), None);
    }

    #[test]
    fn a_release_without_the_installer_or_its_proof_offers_nothing() {
        let deb = "FlintTrade-Desk-0.2.0-linux-x64.deb";
        let proof = "FlintTrade-Desk-0.2.0.sigstore.json";
        let whole = release("v0.2.0", &[deb, proof]);
        assert_eq!(whole.files(Package::Deb).expect("files").version, "0.2.0");
        assert!(whole.files(Package::Windows).is_none());
        assert!(release("v0.2.0", &[deb]).files(Package::Deb).is_none());
        assert!(
            release("v0.3.0", &[deb, proof])
                .files(Package::Deb)
                .is_none()
        );
        assert!(release("../x", &[deb, proof]).files(Package::Deb).is_none());
    }
}
