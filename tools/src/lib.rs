//! Check that every registry package in the application lockfile is listed.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
pub struct Lockfile {
    pub package: Vec<LockPackage>,
}

#[derive(Deserialize)]
pub struct LockPackage {
    pub name: String,
    pub version: String,
    pub source: Option<String>,
    pub checksum: Option<String>,
}

pub fn verify_inventory(lock: &Lockfile, notices: &str) -> Result<()> {
    let text = notices.replace("\r\n", "\n");
    let (_, body) = text
        .split_once("\nPackages\n--------\n")
        .context("missing package inventory")?;
    let (inventory, _) = body
        .split_once("\nLicense texts and notices\n")
        .context("missing notice section")?;
    let entries: BTreeSet<_> = inventory
        .lines()
        .filter_map(|line| line.split_once("  |  "))
        .filter(|(_, license)| !license.trim().is_empty())
        .map(|(id, _)| id)
        .collect();
    for pkg in lock.package.iter().filter(|p| p.source.is_some()) {
        let id = format!("{} {}", pkg.name, pkg.version);
        ensure!(
            entries.contains(id.as_str()),
            "missing notice for {id}. Regenerate THIRD-PARTY-NOTICES.txt with the notices tool"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_matches_exact_package_versions_only() {
        let lock = toml::from_str(
            r#"
            [[package]]
            name = "app"
            version = "0.1"
            [[package]]
            name = "demo"
            version = "1.0"
            source = "registry"
        "#,
        )
        .unwrap();
        let text =
            "\nPackages\n--------\ndemo 1.0  |  MIT\n\nLicense texts and notices\ndemo 1.0  |  MIT";
        verify_inventory(&lock, text).unwrap();
        verify_inventory(&lock, &text.replace('\n', "\r\n")).unwrap();
        assert!(verify_inventory(&lock, &text.replacen("1.0", "1.0.1", 1)).is_err());
        assert!(verify_inventory(&lock, &text.replacen("MIT", "", 1)).is_err());
    }
}
