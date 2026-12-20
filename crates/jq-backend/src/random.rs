//! Random ids and tokens.

/// `bytes` random bytes as hex.
pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    // Without the system's randomness there is no safe token; the server is
    // the only thing that would fail, and it runs on a thread of its own.
    getrandom::fill(&mut buf).expect("system randomness");
    hex(&buf)
}

/// `bytes` as hex digits.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
