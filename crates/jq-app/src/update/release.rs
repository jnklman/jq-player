//! The update manifest (`latest.json` in the latest GitHub release, `scripts/updater-manifest.mjs`) and the
//! signature of what it points to, read as Tauri's updater read them, so copies installed by the Tauri builds and by
//! this program update from the same releases.

use std::collections::HashMap;

use base64::Engine as _;
use jq_i18n::{Detail, detail};
use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;

/// The release key's public half (minisign); only files signed with its private half are installed.
const PUBLIC_KEY: &str = include_str!("../../packaging/updater.pub");

#[derive(Deserialize)]
struct Manifest {
    version: String,
    platforms: HashMap<String, Platform>,
}

#[derive(Deserialize)]
struct Platform {
    /// The `.sig` file's text, base64.
    signature: String,
    url: String,
}

/// A newer release, and the file of it that replaces this copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub signature: String,
}

/// The release `json` offers if it is newer than `current`: the file of the first of `targets` it has. A newer
/// release without a file for this copy is an error (`update_no_download`), not "up to date".
pub fn newer(json: &str, current: &str, targets: &[String]) -> Result<Option<Release>, Detail> {
    let manifest: Manifest = serde_json::from_str(json).map_err(|e| Detail::text(e.to_string()))?;
    let parse = |version: &str| {
        semver::Version::parse(version.trim_start_matches('v')).map_err(|e| Detail::text(e.to_string()))
    };
    if parse(&manifest.version)? <= parse(current)? {
        return Ok(None);
    }
    let platform = targets
        .iter()
        .find_map(|target| manifest.platforms.get(target))
        .ok_or_else(|| detail!("update_no_download"))?;
    Ok(Some(Release {
        version: manifest.version.trim_start_matches('v').to_owned(),
        url: platform.url.clone(),
        signature: platform.signature.clone(),
    }))
}

/// Whether `bytes` are the release `version`'s file, signed with the release key: `signature` is the `.sig` file's
/// text in base64, as the manifest has it, and its trusted comment (which the signature covers) names the version
/// (`version:<v>`, as `cargo xtask bundle` signs). The manifest itself is not signed: without the version, it could
/// pass an older release's file off as a newer one.
pub fn verify(bytes: &[u8], signature: &str, version: &str) -> Result<(), Detail> {
    verify_with(PUBLIC_KEY, bytes, signature, version)
}

fn verify_with(public_key: &str, bytes: &[u8], signature: &str, version: &str) -> Result<(), Detail> {
    let bad = || detail!("update_bad_signature");
    let key = PublicKey::decode(public_key.trim()).map_err(|_| bad())?;
    let text = base64::engine::general_purpose::STANDARD.decode(signature.trim()).map_err(|_| bad())?;
    let text = String::from_utf8(text).map_err(|_| bad())?;
    let signature = Signature::decode(&text).map_err(|_| bad())?;
    key.verify(bytes, &signature, true).map_err(|_| bad())?;
    let named = format!("version:{version}");
    if signature.trusted_comment().split('\t').any(|field| field == named) { Ok(()) } else { Err(bad()) }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn manifest(version: &str) -> String {
        serde_json::json!({
            "version": version,
            "notes": "https://github.com/jnklman/jq-player/releases/tag/v0.6.0",
            "pub_date": "2026-12-01T10:00:00Z",
            "platforms": {
                "windows-x86_64": { "signature": "nsis-sig", "url": "https://example.com/setup.exe" },
                "windows-x86_64-msi": { "signature": "msi-sig", "url": "https://example.com/en-US.msi" },
            }
        })
        .to_string()
    }

    fn targets(installer: &str) -> Vec<String> {
        vec![format!("windows-x86_64-{installer}"), "windows-x86_64".into()]
    }

    #[test]
    fn offers_a_newer_release_for_its_own_installer_first() {
        let msi = newer(&manifest("0.6.0"), "0.5.0", &targets("msi")).unwrap().unwrap();
        assert_eq!(msi.version, "0.6.0");
        assert_eq!(msi.signature, "msi-sig");
        // The NSIS copy has no target of its own in the manifest: it takes the system's.
        let nsis = newer(&manifest("v0.6.0"), "0.5.0", &targets("nsis")).unwrap().unwrap();
        assert_eq!(nsis.url, "https://example.com/setup.exe");
    }

    #[test]
    fn the_same_or_an_older_release_is_no_update_and_pre_releases_count() {
        assert_eq!(newer(&manifest("0.5.0"), "0.5.0", &targets("nsis")), Ok(None));
        assert_eq!(newer(&manifest("0.4.9"), "0.5.0", &targets("nsis")), Ok(None));
        assert!(newer(&manifest("0.6.0-beta.1"), "0.5.0", &targets("nsis")).unwrap().is_some());
        assert_eq!(newer(&manifest("0.6.0-beta.1"), "0.6.0", &targets("nsis")), Ok(None));
    }

    #[test]
    fn a_newer_release_without_a_file_for_this_copy_is_an_error() {
        let linux = vec!["linux-x86_64-deb".to_owned(), "linux-x86_64".to_owned()];
        assert_eq!(newer(&manifest("0.6.0"), "0.5.0", &linux), Err(detail!("update_no_download")));
        assert!(newer("not json", "0.5.0", &linux).is_err());
    }

    /// Signs as the packaging does (Tauri's key format): the `.sig` file's text in base64.
    fn signed(bytes: &[u8], trusted: &str) -> (String, String) {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let signature =
            minisign::sign(Some(&pair.pk), &pair.sk, Cursor::new(bytes), Some(trusted), None).unwrap();
        let encode = |text: String| base64::engine::general_purpose::STANDARD.encode(text);
        (pair.pk.to_box().unwrap().to_string(), encode(signature.to_string()))
    }

    #[test]
    fn installs_only_what_the_key_signed() {
        let (key, signature) = signed(b"installer", "timestamp:0\tfile:x\tversion:1.2.0");
        assert_eq!(verify_with(&key, b"installer", &signature, "1.2.0"), Ok(()));
        let bad = Err(detail!("update_bad_signature"));
        assert_eq!(verify_with(&key, b"tampered", &signature, "1.2.0"), bad);
        assert_eq!(verify_with(&key, b"installer", "not base64", "1.2.0"), bad);
        // An older release's file offered as a newer one, or one signed without its version (the Tauri builds').
        assert_eq!(verify_with(&key, b"installer", &signature, "1.3.0"), bad);
        let (key, unversioned) = signed(b"installer", "timestamp:0\tfile:x");
        assert_eq!(verify_with(&key, b"installer", &unversioned, "1.2.0"), bad);
        // Signed with another key: the release key refuses it.
        assert_eq!(verify(b"installer", &signature, "1.2.0"), bad);
    }

    #[test]
    fn the_release_key_reads() {
        assert!(PublicKey::decode(PUBLIC_KEY.trim()).is_ok());
    }
}
