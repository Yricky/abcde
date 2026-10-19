//! Bounded standalone ABC / HAP input. ZIP paths are never extracted to disk.
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufReader, Read},
    path::Path,
};

const MAX_ABC_BYTES: u64 = 512 * 1024 * 1024;

pub fn entries(path: &Path) -> Result<Vec<String>> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut magic = [0; 8];
    file.read_exact(&mut magic)?;
    if &magic == b"PANDA\0\0\0" {
        return Ok(vec![String::new()]);
    }
    let archive = zip::ZipArchive::new(File::open(path)?)
        .context("input is neither ABC nor a ZIP/HAP archive")?;
    let mut names: Vec<_> = archive
        .file_names()
        .filter(|n| n.ends_with(".abc"))
        .map(str::to_owned)
        .collect();
    names.sort();
    ensure!(!names.is_empty(), "archive contains no .abc entries");
    Ok(names)
}

pub fn read(path: &Path, entry: &str) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    if entry.is_empty() {
        bounded(file.metadata()?.len(), file)
    } else {
        let mut archive = zip::ZipArchive::new(file)?;
        let item = archive
            .by_name(entry)
            .with_context(|| format!("ABC entry {entry:?}"))?;
        bounded(item.size(), item)
    }
}

fn bounded(size: u64, reader: impl Read) -> Result<Vec<u8>> {
    ensure!(
        size <= MAX_ABC_BYTES,
        "ABC exceeds {} MiB limit",
        MAX_ABC_BYTES / 1024 / 1024
    );
    let mut bytes = Vec::with_capacity(size as usize);
    reader.take(MAX_ABC_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == size,
        "ABC size differs from declared size"
    );
    Ok(bytes)
}

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub fn file_digest(path: &Path) -> Result<String> {
    let mut reader = BufReader::new(File::open(path)?);
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 128 * 1024];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}
