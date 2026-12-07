use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Deserialize)]
struct LatestPointer {
    run_id: String,
    #[serde(default)]
    as_of: Option<String>,
    #[serde(default)]
    delivery_dir: Option<String>,
    #[serde(default)]
    documents_count: Option<u64>,
    #[serde(default)]
    chunks_count: Option<u64>,
    #[serde(default)]
    benchmark_cases: Option<u64>,
    #[serde(default)]
    verified_ok: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct Release {
    pub run_id: String,
    pub as_of: Option<String>,
    pub delivery_dir: PathBuf,
    pub documents_count: u64,
    pub chunks_count: u64,
    pub benchmark_cases: u64,
    pub verified_ok: bool,
}

#[derive(Debug, Clone)]
pub struct ChecksumEntry {
    pub path: String,
    pub sha256: String,
}

pub fn resolve(data_root: &Path) -> Result<Release> {
    let latest_path = data_root.join("ccnu_kb").join("LATEST.json");
    let latest: LatestPointer = serde_json::from_reader(
        File::open(&latest_path)
            .with_context(|| format!("failed to open {}", latest_path.display()))?,
    )
    .with_context(|| format!("failed to parse {}", latest_path.display()))?;

    let fallback = data_root
        .join("ccnu_kb")
        .join("releases")
        .join(&latest.run_id)
        .join("05_delivery");

    let delivery_dir = match latest.delivery_dir.as_deref() {
        Some(value) if Path::new(value).is_absolute() && Path::new(value).exists() => {
            PathBuf::from(value)
        }
        _ => fallback,
    };

    if !delivery_dir.exists() {
        bail!(
            "delivery directory does not exist: {}",
            delivery_dir.display()
        );
    }

    Ok(Release {
        run_id: latest.run_id,
        as_of: latest.as_of,
        delivery_dir,
        documents_count: latest.documents_count.unwrap_or(0),
        chunks_count: latest.chunks_count.unwrap_or(0),
        benchmark_cases: latest.benchmark_cases.unwrap_or(0),
        verified_ok: latest.verified_ok.unwrap_or(false),
    })
}

pub fn verify_checksums(delivery_dir: &Path) -> Result<Vec<ChecksumEntry>> {
    let checksum_path = delivery_dir.join("checksums.sha256");
    let file = File::open(&checksum_path)
        .with_context(|| format!("failed to open {}", checksum_path.display()))?;
    let reader = BufReader::new(file);
    let mut entries = Vec::new();
    let mut failures = Vec::new();

    for line in reader.lines() {
        let line = line?;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(expected) = parts.next() else {
            continue;
        };
        let relative = parts.collect::<Vec<_>>().join(" ");
        if relative.is_empty() {
            continue;
        }
        let path = delivery_dir.join(&relative);
        let actual =
            sha256_file(&path).with_context(|| format!("failed to hash {}", path.display()))?;
        if !actual.eq_ignore_ascii_case(expected) {
            failures.push(format!("{relative}: expected {expected}, got {actual}"));
        }
        entries.push(ChecksumEntry {
            path: relative,
            sha256: actual,
        });
    }

    if !failures.is_empty() {
        bail!("checksum verification failed: {}", failures.join("; "));
    }
    Ok(entries)
}

pub fn count_jsonl_gz(path: &Path) -> Result<u64> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let reader = BufReader::new(GzDecoder::new(file));
    let mut count = 0u64;
    for line in reader.lines() {
        line?;
        count += 1;
    }
    Ok(count)
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}
