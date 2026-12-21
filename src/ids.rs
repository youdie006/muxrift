//! Stable message identifiers.

use sha2::{Digest, Sha256};

/// Return the first eight lowercase hexadecimal digits of a mail's SHA-256.
///
/// Each UTF-8 field is prefixed with its byte length as a little-endian u64,
/// so field boundaries remain unambiguous.
///
/// ```
/// # let root = tempfile::tempdir().unwrap();
/// # for name in ["HOME", "MUXRIFT_HOME", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
/// #     let path = root.path().join(name);
/// #     std::fs::create_dir(&path).unwrap();
/// #     std::env::set_var(name, path);
/// # }
/// assert_eq!(muxrift::ids::mail_id("target", "sender", "hello").len(), 8);
/// ```
pub fn mail_id(sid: &str, sender: &str, body: &str) -> String {
    let mut hash = Sha256::new();
    for field in [sid, sender, body] {
        hash.update((field.len() as u64).to_le_bytes());
        hash.update(field.as_bytes());
    }
    hash.finalize()[..4]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
