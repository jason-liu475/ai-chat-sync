//! Collect third-party notices from verified, cached Cargo crates. Offline only.
use anyhow::{Context, Result, bail, ensure};
use flate2::read::GzDecoder;
use regex::Regex;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    env, fs,
    io::Read,
    path::{Path, PathBuf},
};
use tar::Archive;

const HEADER: &str = r#"AI Chat Sync | Third-party notices
===================================

This inventory covers crates in Cargo.lock for Windows, macOS and Linux.
It also includes build dependencies and packages for other targets. An entry
does not mean every binary uses the package or every optional component.
The only omitted crate is r-efi 7.2.0, used by getrandom for UEFI only.

Each entry gives the upstream package, version, license expression and
references to files in the original package. Identical texts share a number.
License alternatives and third-party terms apply to their own components.
This document does not grant a license to AI Chat Sync itself.

The original, unmodified source for each listed package is available at
https://crates.io/crates/{name}/{version} using the name and version below.
In particular, the MPL-2.0 source for option-ext is available at
https://crates.io/crates/option-ext/0.2.0.

SQLite is bundled through libsqlite3-sys. SQLCipher is not enabled.
The Zstandard source tree includes alternative BSD and GPLv2 texts.
ring includes notices for BoringSSL, fiat-crypto and once_cell.

Generated offline by running cargo run --manifest-path tools/Cargo.toml --bin notices
after fetching the locked dependencies. This inventory covers the Cargo
packages, not the compiler, platform SDKs or system runtime libraries.
"#;

#[derive(Deserialize)]
struct Lockfile {
    package: Vec<LockPackage>,
}

#[derive(Deserialize)]
struct LockPackage {
    name: String,
    version: String,
    source: Option<String>,
    checksum: Option<String>,
}

#[derive(Deserialize)]
struct Manifest {
    package: ManifestPackage,
}

#[derive(Deserialize)]
struct ManifestPackage {
    name: String,
    version: String,
    license: Option<String>,
    #[serde(rename = "license-file")]
    license_file: Option<String>,
}

fn find_crate(cache: &Path, name: &str, version: &str, checksum: &str) -> Result<PathBuf> {
    let filename = format!("{name}-{version}.crate");
    for entry in fs::read_dir(cache)? {
        let candidate = entry?.path().join(&filename);
        if candidate.is_file() {
            let digest = hex::encode(Sha256::digest(fs::read(&candidate)?));
            if digest == checksum {
                return Ok(candidate);
            }
        }
    }
    bail!("missing or unverified cached archive for {name}-{version}")
}

fn normalize_text(raw: &[u8]) -> Result<String> {
    let s = std::str::from_utf8(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw))?;
    Ok(s.replace("\r\n", "\n").trim_matches('\n').to_owned())
}

fn collect(cache: &Path, pkg: &LockPackage, notice_re: &Regex) -> Result<(String, BTreeMap<String, String>)> {
    let prefix = format!("{}-{}", pkg.name, pkg.version);
    let checksum = pkg
        .checksum
        .as_deref()
        .context("missing checksum for registry package")?;
    let archive_path = find_crate(cache, &pkg.name, &pkg.version, checksum)?;
    let dec = GzDecoder::new(fs::File::open(archive_path)?);
    let mut archive = Archive::new(dec);
    let mut entries = BTreeMap::<String, String>::new();
    for item in archive.entries()? {
        let mut item = item?;
        if !item.header().entry_type().is_file() {
            continue;
        }
        let path = item.path()?.to_string_lossy().replace('\\', "/");
        let Some(rel) = path.strip_prefix(&format!("{prefix}/")) else {
            continue;
        };
        if pkg.name == "libsqlite3-sys" && rel.starts_with("sqlcipher/") {
            continue;
        }
        let file_name = rel.rsplit('/').next().unwrap_or(rel);
        let interesting = rel == "Cargo.toml"
            || notice_re.is_match(file_name)
            || (pkg.name == "libsqlite3-sys" && rel == "sqlite3/sqlite3.h")
            || (pkg.name == "zstd-sys" && rel == "zstd/lib/common/xxhash.h");
        if !interesting {
            continue;
        }
        let mut buf = Vec::new();
        item.read_to_end(&mut buf)?;
        if let Ok(text) = normalize_text(&buf) {
            entries.insert(rel.to_owned(), text);
        }
    }
    let manifest: Manifest = toml::from_str(
        entries
            .get("Cargo.toml")
            .context("missing Cargo.toml inside crate")?,
    )?;
    ensure!(
        manifest.package.name == pkg.name && manifest.package.version == pkg.version,
        "manifest mismatch for {prefix}"
    );
    let mut notices = BTreeMap::new();
    for (rel, body) in &entries {
        if rel == "Cargo.toml"
            || rel == "sqlite3/sqlite3.h"
            || rel == "zstd/lib/common/xxhash.h"
        {
            continue;
        }
        let file_name = rel.rsplit('/').next().unwrap_or(rel);
        if notice_re.is_match(file_name)
            || manifest.package.license_file.as_deref() == Some(rel.as_str())
        {
            notices.insert(rel.clone(), body.clone());
        }
    }
    if pkg.name == "libsqlite3-sys"
        && let Some(src) = entries.get("sqlite3/sqlite3.h")
    {
        ensure!(
            src.chars().take(512).collect::<String>().contains("author disclaims copyright"),
            "review the bundled SQLite copyright statement"
        );
        let head = src.split("\n*******").next().unwrap_or(src);
        notices.insert("sqlite3/sqlite3.h (opening statement)".into(), format!("{head}\n*/"));
    }
    if pkg.name == "zstd-sys"
        && let Some(src) = entries.get("zstd/lib/common/xxhash.h")
    {
        let head = src.split("*/").next().unwrap_or(src);
        notices.insert("zstd/lib/common/xxhash.h (opening notice)".into(), format!("{head}*/"));
    }
    ensure!(
        !notices.is_empty() && notices.values().all(|v| !v.is_empty()),
        "no valid notice for {prefix}"
    );
    let license_id = manifest
        .package
        .license
        .or(manifest.package.license_file)
        .context("missing license metadata")?;
    Ok((license_id, notices))
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("missing repo root")?;
    let cargo_home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".cargo")))
        .context("cannot locate CARGO_HOME")?;
    let cache = cargo_home.join("registry/cache");
    let lock: Lockfile = toml::from_str(&fs::read_to_string(root.join("Cargo.lock"))?)?;
    let notice_re =
        Regex::new(r"(?i)^(?:licen[cs]e|unlicense|copying|copyright|notice|authors)(?:[-._].*)?$")?;
    let mut inventory = Vec::new();
    let mut text_ids = HashMap::<String, usize>::new();
    let mut ordered_texts = Vec::<String>::new();

    for pkg in &lock.package {
        if pkg.source.is_none() || (pkg.name == "r-efi" && pkg.version == "7.2.0") {
            continue;
        }
        let (license_id, files) = collect(&cache, pkg, &notice_re)?;
        inventory.push(format!("\n{} {}  |  {}", pkg.name, pkg.version, license_id));
        for (filename, body) in files {
            let next_id = ordered_texts.len() + 1;
            let id = *text_ids.entry(body.clone()).or_insert_with(|| {
                ordered_texts.push(body);
                next_id
            });
            inventory.push(format!("  [{id:03}] {filename}"));
        }
    }

    let mut result = String::new();
    result.push_str(HEADER);
    result.push_str("\nPackages\n--------\n");
    for line in inventory {
        result.push_str(&line);
        result.push('\n');
    }
    result.push_str("\n\nLicense texts and notices\n-------------------------\n");
    for (idx, body) in ordered_texts.iter().enumerate() {
        result.push_str(&format!("\n[{:03}] {}\n", idx + 1, "=".repeat(65)));
        result.push_str(body);
        result.push('\n');
    }

    let user_path_re = Regex::new(r"(?i)[a-z]:[\\/]users[\\/]")?;
    if let Some(home) = dirs::home_dir() {
        let home_str = home.to_string_lossy().to_lowercase();
        ensure!(
            !result.to_lowercase().contains(&home_str),
            "unexpected local profile path in notices"
        );
    }
    ensure!(
        !user_path_re.is_match(&result),
        "unexpected local Windows user path in notices"
    );

    let out = root.join("THIRD-PARTY-NOTICES.txt");
    fs::write(&out, result.as_bytes())?;
    println!(
        "{}: {} different texts, {} bytes",
        out.file_name().unwrap().to_string_lossy(),
        ordered_texts.len(),
        result.len()
    );
    Ok(())
}
