//! Signs the updater files as Tauri's CLI did, with the same key (`TAURI_SIGNING_PRIVATE_KEY`: the minisign secret
//! key file's text in base64, or a path to such a file; `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`, empty if it has none).
//! `<file>.sig` holds the signature file's text in base64, its trusted comment the time, the file's name and the
//! version (which the updater checks, so a manifest cannot pass an older release off as a newer one).

use std::path::{Path, PathBuf};

use base64::Engine as _;
use minisign::{SecretKey, SecretKeyBox};

use crate::Result;

/// The environment variables of the release key and its password.
pub const KEY: &str = "TAURI_SIGNING_PRIVATE_KEY";
pub const PASSWORD: &str = "TAURI_SIGNING_PRIVATE_KEY_PASSWORD";

/// The release key from the environment, `None` without one.
pub fn key_from_env() -> Result<Option<SecretKey>> {
    let Some(key) = std::env::var(KEY).ok().filter(|key| !key.trim().is_empty()) else {
        return Ok(None);
    };
    let key = match std::fs::read_to_string(key.trim()) {
        Ok(file) => file,
        Err(_) => key,
    };
    let password = std::env::var(PASSWORD).unwrap_or_default();
    decode(&key, password).map(Some)
}

fn decode(key: &str, password: String) -> Result<SecretKey> {
    let text = base64::engine::general_purpose::STANDARD
        .decode(key.trim())
        .map_err(|e| format!("the signing key is not base64: {e}"))?;
    let text = String::from_utf8(text).map_err(|_| "the signing key is not text")?;
    let boxed =
        SecretKeyBox::from_string(&text).map_err(|e| format!("the signing key does not read: {e}"))?;
    boxed.into_secret_key(Some(password)).map_err(|e| format!("the signing key's password is wrong: {e}"))
}

/// The `.sig` file's content for `bytes` named `name`.
fn signature(key: &SecretKey, bytes: &[u8], name: &str, version: &str) -> Result<String> {
    if name.contains(['\t', '\r', '\n']) || version.contains(['\t', '\r', '\n']) {
        return Err(format!("cannot sign {name:?}: tab or line break in its name or version"));
    }
    let seconds =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let trusted = format!("timestamp:{seconds}\tfile:{name}\tversion:{version}");
    let signature = minisign::sign(None, key, bytes, Some(&trusted), Some("signature from tauri secret key"))
        .map_err(|e| format!("signing {name}: {e}"))?;
    Ok(base64::engine::general_purpose::STANDARD.encode(signature.to_string()))
}

/// `<file>.sig`.
fn signature_path(file: &Path) -> PathBuf {
    let mut path = file.as_os_str().to_owned();
    path.push(".sig");
    path.into()
}

/// Removes `<file>.sig`, if there is one: it belongs to an earlier file of this name.
pub fn remove_signature(file: &Path) -> Result {
    let path = signature_path(file);
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", path.display())),
        _ => Ok(()),
    }
}

/// Writes `<file>.sig`.
pub fn sign_file(key: &SecretKey, file: &Path, version: &str) -> Result {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let name = file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let sig = signature(key, &bytes, &name, version)?;
    let path = signature_path(file);
    std::fs::write(&path, sig).map_err(|e| format!("{}: {e}", path.display()))?;
    eprintln!("signed {}", file.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unsigned_file_keeps_no_earlier_signature() {
        let dir = std::env::temp_dir().join(format!("jq-player-sign-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("jQ Player setup.exe");
        std::fs::write(dir.join("jQ Player setup.exe.sig"), "of an earlier file").unwrap();
        remove_signature(&file).unwrap();
        remove_signature(&file).unwrap();
        let left = std::fs::read_dir(&dir).unwrap().count();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn signs_in_tauris_format_with_the_version() {
        let pair = minisign::KeyPair::generate_encrypted_keypair(
            minisign::KeyAlgorithm::Ed25519,
            Some("secret".into()),
        )
        .unwrap();
        let key_text = pair.sk.to_box(None).unwrap().to_string();
        let encoded = base64::engine::general_purpose::STANDARD.encode(key_text);
        assert!(decode(&encoded, "wrong".into()).is_err());
        let key = decode(&encoded, "secret".into()).unwrap();
        let sig = signature(&key, b"installer", "jQ Player_1.0.0_x64-setup.exe", "1.0.0").unwrap();
        let text = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(sig).unwrap()).unwrap();
        let boxed = minisign::SignatureBox::from_string(&text).unwrap();
        assert!(
            boxed.trusted_comment().unwrap().ends_with("\tfile:jQ Player_1.0.0_x64-setup.exe\tversion:1.0.0")
        );
        let public = minisign::PublicKey::from_box(pair.pk.to_box().unwrap()).unwrap();
        assert!(
            minisign::verify(&public, &boxed, std::io::Cursor::new(b"installer"), true, false, false).is_ok()
        );
    }
}
