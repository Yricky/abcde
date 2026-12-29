use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    fs::{self, OpenOptions},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

/// Non-scan commands must never overwrite existing files or write `--out` onto `--ir`.
pub fn check_output_targets(out: Option<&Path>, ir: Option<&Path>) -> Result<()> {
    for path in [out, ir].into_iter().flatten() {
        ensure!(
            fs::symlink_metadata(path).is_err(),
            "output already exists: {}",
            path.display()
        );
    }
    if let (Some(out), Some(ir)) = (out, ir) {
        let absolute = |p: &Path| -> Result<PathBuf> {
            let parent = p
                .parent()
                .filter(|v| !v.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok(parent
                .canonicalize()?
                .join(p.file_name().context("output must name a file")?))
        };
        ensure!(
            absolute(out)? != absolute(ir)?,
            "--out and --ir must use different files"
        );
    }
    Ok(())
}

pub fn output(text: &str, path: Option<&Path>) -> Result<()> {
    if let Some(path) = path {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .with_context(|| format!("create {}", path.display()))?;
        file.write_all(text.as_bytes())?;
    } else {
        let mut stdout = std::io::stdout().lock();
        writeln!(stdout, "{text}")?;
    }
    Ok(())
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut writer = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(path)?);
    serde_json::to_writer_pretty(&mut writer, value)?;
    writer.write_all(b"\n")?;
    writer.flush()?;
    Ok(())
}

pub fn write_jsonl<T: Serialize>(path: &Path, values: &[T]) -> Result<()> {
    let mut writer = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(path)?);
    for value in values {
        serde_json::to_writer(&mut writer, value)?;
        writer.write_all(b"\n")?;
    }
    writer.flush()?;
    Ok(())
}
