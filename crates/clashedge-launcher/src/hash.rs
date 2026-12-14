//! SHA-256 helpers shared by the data baseline and the update transaction.

use anyhow::Result;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub(crate) fn sha256_reader(reader: &mut impl Read) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex(&hasher.finalize()))
}

pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    sha256_reader(&mut file)
}

/// Hashes an already-open handle and rewinds it, so the caller can keep the
/// exclusive handle across verification and extraction.
pub(crate) fn sha256_locked(file: &mut File) -> Result<String> {
    file.seek(SeekFrom::Start(0))?;
    let hash = sha256_reader(file)?;
    file.seek(SeekFrom::Start(0))?;
    Ok(hash)
}
