//! What tests of several modules use.

use std::path::PathBuf;

/// A new, empty folder, gone with the test.
pub(crate) fn tempdir(name: &str) -> PathBuf {
    jq_testdir::folder(&format!("jq-backend-{name}"))
}
