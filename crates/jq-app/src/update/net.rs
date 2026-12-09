//! The updater's downloads over HTTPS (ureq with rustls on ring, the system's certificates and proxy variables). They
//! block: run them on a thread of their own, never on the UI thread.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use jq_i18n::{Detail, detail};

/// Where the latest release's manifest is (the Tauri builds' endpoint).
pub const MANIFEST_URL: &str = "https://github.com/jnklman/jq-player/releases/latest/download/latest.json";
/// Connecting, waiting for the answer, each read: longer is a network that does not work.
const TIMEOUT: Duration = Duration::from_secs(20);
/// No installer is this large; a server sending more is not sending one.
const MAX_DOWNLOAD: u64 = 512 << 20;
/// The manifest is a few hundred bytes.
const MAX_MANIFEST: u64 = 1 << 20;

// ring without post-quantum key exchange: aws-lc-rs would bring a C library to build, and what is downloaded is
// checked by its signature anyway.
#[allow(deprecated)]
fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(TIMEOUT))
        .timeout_recv_response(Some(TIMEOUT))
        .timeout_per_read(Some(TIMEOUT))
        .user_agent(concat!("jq-player/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

fn failed(error: impl std::fmt::Display) -> Detail {
    Detail::text(error.to_string())
}

/// The manifest's text.
pub fn manifest() -> Result<String, Detail> {
    let mut response = agent().get(MANIFEST_URL).call().map_err(failed)?;
    response.body_mut().with_config().limit(MAX_MANIFEST).read_to_string().map_err(failed)
}

/// The file at `url`, telling `progress` how much has arrived and how much there is (if the server says).
pub fn download(url: &str, mut progress: impl FnMut(u64, Option<u64>)) -> Result<Vec<u8>, Detail> {
    let mut response = agent().get(url).call().map_err(failed)?;
    let total = response.body().content_length();
    if total.is_some_and(|total| total > MAX_DOWNLOAD) {
        return Err(detail!("update_too_large"));
    }
    let mut reader = response.body_mut().with_config().limit(MAX_DOWNLOAD).reader();
    let mut bytes = Vec::with_capacity(total.unwrap_or(0) as usize);
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let read = reader.read(&mut chunk).map_err(failed)?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
        progress(bytes.len() as u64, total);
    }
    Ok(bytes)
}
