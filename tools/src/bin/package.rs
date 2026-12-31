//! Pack one release, checking CPU, executable format, and (for musl) static linkage.
use ai_chat_sync_tools::verify_inventory;
use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
};
use tar::{Archive, Builder, Header};
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

const NAME: &str = "ai-chat-sync";

#[derive(Parser)]
struct Args {
    #[arg(long)]
    target: String,
    #[arg(long)]
    binary: PathBuf,
    #[arg(long)]
    arm64: Option<PathBuf>,
    #[arg(long)]
    out: Option<PathBuf>,
}

fn read_u16_le(data: &[u8], off: usize) -> Result<u16> {
    let bytes: [u8; 2] = data
        .get(off..off + 2)
        .context("truncated header")?
        .try_into()?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32_le(data: &[u8], off: usize) -> Result<u32> {
    let bytes: [u8; 4] = data
        .get(off..off + 4)
        .context("truncated header")?
        .try_into()?;
    Ok(u32::from_le_bytes(bytes))
}

fn read_u64_le(data: &[u8], off: usize) -> Result<u64> {
    let bytes: [u8; 8] = data
        .get(off..off + 8)
        .context("truncated header")?
        .try_into()?;
    Ok(u64::from_le_bytes(bytes))
}

fn cpu_label(triple: &str) -> Result<&'static str> {
    match triple.split('-').next().unwrap_or("") {
        "x86_64" => Ok("x64"),
        "aarch64" => Ok("arm64"),
        "i686" => Ok("x86"),
        "armv7" => Ok("armv7"),
        other => bail!("unsupported CPU architecture: {other}"),
    }
}

fn package_entrypoint(label: &str) -> (&'static str, &'static [u8]) {
    if label.ends_with("-musl") {
        (
            "CLI-ONLY.txt",
            concat!(
                "This static Linux build includes the CLI and MCP server. Run ./ai-chat-sync --help or ./ai-chat-sync repo --help.\n",
                "Linux 静态版提供命令行和 MCP 服务。执行 ./ai-chat-sync --help 或 ./ai-chat-sync repo --help 查看用法。\n"
            ).as_bytes()
        )
    } else if label.starts_with("windows-") {
        (
            "ai-chat-sync-ui.cmd",
            concat!(
                "@echo off\r\n",
                "setlocal DisableDelayedExpansion\r\n",
                "set \"exe=%~dp0ai-chat-sync.exe\"\r\n",
                "if not exist \"%exe%\" set \"exe=%LOCALAPPDATA%\\AIChatSync\\bin\\ai-chat-sync.exe\"\r\n",
                "\"%exe%\" ui\r\n",
                "if errorlevel 1 (pause & exit /b 1)\r\n"
            )
            .as_bytes(),
        )
    } else {
        let name = if label.starts_with("macos-") {
            "ai-chat-sync-ui.command"
        } else {
            "ai-chat-sync-ui.sh"
        };
        (
            name,
            concat!(
                "#!/bin/sh\n",
                "set -eu\n",
                "unset CDPATH\n",
                "base=$(cd -P \"$(dirname \"$0\")\" && pwd -P)\n",
                "exe=$base/ai-chat-sync\n",
                "[ -f \"$exe\" ] || exe=$HOME/.local/bin/ai-chat-sync\n",
                "exec \"$exe\" ui\n"
            )
            .as_bytes(),
        )
    }
}

fn inspect_mach(data: &[u8], cpu: &str) -> Result<(u32, u32)> {
    let expected = match cpu {
        "x64" => 0x0100_0007,
        "arm64" => 0x0100_000C,
        _ => bail!("unsupported macOS CPU: {cpu}"),
    };
    let magic = read_u32_le(data, 0)?;
    let machine = read_u32_le(data, 4)?;
    let subtype = read_u32_le(data, 8)?;
    let filetype = read_u32_le(data, 12)?;
    let count = read_u32_le(data, 16)?;
    let size = read_u32_le(data, 20)? as usize;
    ensure!(
        magic == 0xFEED_FACF && machine == expected && filetype == 2,
        "invalid Mach-O or CPU"
    );
    let mut pos = 32usize;
    let mut minimum = None;
    let mut signed = false;
    let mut libs = Vec::new();
    for _ in 0..count {
        let cmd = read_u32_le(data, pos)?;
        let length = read_u32_le(data, pos + 4)? as usize;
        ensure!(
            8 <= length && length <= data.len().saturating_sub(pos),
            "invalid Mach-O command"
        );
        if cmd == 0x32 {
            let platform = read_u32_le(data, pos + 8)?;
            ensure!(platform == 1, "expected macOS");
            minimum = Some(read_u32_le(data, pos + 12)?);
        } else if cmd == 0x24 {
            minimum = Some(read_u32_le(data, pos + 8)?);
        } else if cmd == 0x1D {
            let off = read_u32_le(data, pos + 8)? as usize;
            let n = read_u32_le(data, pos + 12)? as usize;
            signed = n > 0
                && n <= data.len().saturating_sub(off)
                && data.get(off..off + 4) == Some(&[0xFA, 0xDE, 0x0C, 0xC0]);
        } else if matches!(cmd, 0xC | 0x8000_0018 | 0x8000_001F) {
            let name_off = read_u32_le(data, pos + 8)? as usize;
            let slice = data
                .get(pos + name_off..pos + length)
                .context("invalid dylib name offset")?;
            let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
            let lib = std::str::from_utf8(&slice[..end])?;
            ensure!(
                lib.starts_with("/usr/lib/") || lib.starts_with("/System/Library/"),
                "non-system library {lib}"
            );
            libs.push(lib.to_owned());
        }
        pos += length;
    }
    ensure!(
        pos == size + 32 && minimum.is_some() && !libs.is_empty(),
        "missing macOS load commands"
    );
    ensure!(cpu != "arm64" || signed, "unsigned arm64 image");
    let min = minimum.unwrap();
    println!(
        "{cpu} macOS target {}.{}, code signature={signed}, libraries={libs:?}",
        min >> 16,
        (min >> 8) & 255
    );
    Ok((machine, subtype))
}

fn universal(intel: &[u8], arm: &[u8]) -> Result<Vec<u8>> {
    let mut result = Vec::with_capacity(intel.len() + arm.len() + 32768);
    result.extend_from_slice(&0xCAFE_BABEu32.to_be_bytes());
    result.extend_from_slice(&2u32.to_be_bytes());
    result.resize(48, 0);
    for (index, (cpu, data)) in [("x64", intel), ("arm64", arm)].into_iter().enumerate() {
        let (machine, subtype) = inspect_mach(data, cpu)?;
        let pad = (16384 - (result.len() % 16384)) % 16384;
        result.resize(result.len() + pad, 0);
        let offset = u32::try_from(result.len())?;
        let len = u32::try_from(data.len())?;
        let slot = 8 + 20 * index;
        result[slot..slot + 4].copy_from_slice(&machine.to_be_bytes());
        result[slot + 4..slot + 8].copy_from_slice(&subtype.to_be_bytes());
        result[slot + 8..slot + 12].copy_from_slice(&offset.to_be_bytes());
        result[slot + 12..slot + 16].copy_from_slice(&len.to_be_bytes());
        result[slot + 16..slot + 20].copy_from_slice(&14u32.to_be_bytes());
        result.extend_from_slice(data);
    }
    Ok(result)
}

fn inspect_binary(target: &str, data: Vec<u8>, arm64: Option<&Path>) -> Result<(String, Vec<u8>)> {
    if target == "universal-apple-darwin" {
        let arm = arm64.context("specify --binary Intel --arm64 AppleSilicon")?;
        let fat = universal(&data, &fs::read(arm)?)?;
        return Ok(("macos-universal".into(), fat));
    }
    ensure!(
        arm64.is_none(),
        "--arm64 is only for universal-apple-darwin"
    );
    let cpu = cpu_label(target)?;
    if target.contains("-windows-") {
        let expected = match cpu {
            "x64" => 0x8664,
            "x86" => 0x014C,
            "arm64" => 0xAA64,
            _ => bail!("unsupported Windows CPU: {cpu}"),
        };
        let pe = read_u32_le(&data, 60)? as usize;
        ensure!(
            data.get(0..2) == Some(b"MZ")
                && data.get(pe..pe + 4) == Some(b"PE\0\0")
                && read_u16_le(&data, pe + 4)? == expected,
            "invalid PE or CPU"
        );
        return Ok((format!("windows-{cpu}"), data));
    }
    if target.ends_with("-apple-darwin") {
        inspect_mach(&data, cpu)?;
        return Ok((format!("macos-{cpu}"), data));
    }
    ensure!(target.contains("-linux-"), "unsupported target: {target}");
    let expected = match cpu {
        "x64" => 62,
        "x86" => 3,
        "arm64" => 183,
        "armv7" => 40,
        _ => bail!("unsupported Linux CPU: {cpu}"),
    };
    ensure!(
        data.get(0..4) == Some(b"\x7fELF")
            && data.get(5) == Some(&1)
            && read_u16_le(&data, 18)? == expected,
        "invalid ELF or CPU"
    );
    if target.contains("musl") {
        let class = *data.get(4).context("truncated ELF")?;
        let phoff = if class == 1 {
            read_u32_le(&data, 28)? as usize
        } else {
            usize::try_from(read_u64_le(&data, 32)?)?
        };
        let (size_off, count_off) = if class == 1 { (42, 44) } else { (54, 56) };
        let entry_size = read_u16_le(&data, size_off)? as usize;
        let count = read_u16_le(&data, count_off)? as usize;
        ensure!(count > 0, "ELF has no program headers");
        for i in 0..count {
            let p_type = read_u32_le(&data, phoff + i * entry_size)?;
            ensure!(p_type != 3, "musl binary requires a dynamic loader");
        }
        return Ok((format!("linux-{cpu}-musl"), data));
    }
    Ok((format!("linux-{cpu}-gnu"), data))
}

fn read_version(root: &Path) -> Result<String> {
    let text = fs::read_to_string(root.join("Cargo.toml"))?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("version = \"")
            && let Some(ver) = rest.strip_suffix('"')
        {
            return Ok(ver.to_owned());
        }
    }
    bail!("could not find version in Cargo.toml")
}

fn main() -> Result<()> {
    let args = Args::parse();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .context("missing repo root")?;
    let version = read_version(root)?;
    let out = args.out.unwrap_or_else(|| root.join("dist"));
    let (label, data) =
        inspect_binary(&args.target, fs::read(&args.binary)?, args.arm64.as_deref())?;
    let is_win = label.starts_with("windows-");
    let exe_name = if is_win {
        format!("{NAME}.exe")
    } else {
        NAME.to_owned()
    };
    let script_name = if is_win { "setup.ps1" } else { "setup.sh" };
    let (launcher_name, launcher_bytes) = package_entrypoint(&label);
    let executable_launcher = !label.ends_with("-musl");
    let sha_hex = format!("{}\n", hex::encode(Sha256::digest(&data)));

    let mut files = BTreeMap::<String, Vec<u8>>::new();
    files.insert(exe_name.clone(), data);
    files.insert(script_name.to_owned(), fs::read(root.join(script_name))?);
    files.insert(launcher_name.to_owned(), launcher_bytes.to_vec());
    files.insert("SHA256.txt".to_owned(), sha_hex.into_bytes());
    let notices = fs::read_to_string(root.join("THIRD-PARTY-NOTICES.txt"))?;
    let lock = toml::from_str(&fs::read_to_string(root.join("Cargo.lock"))?)?;
    verify_inventory(&lock, &notices)?;
    files.insert("THIRD-PARTY-NOTICES.txt".into(), notices.into_bytes());
    for doc in [
        "LICENSE",
        "README.md",
        "README.zh-CN.md",
        "docs/cover.svg",
        "docs/guide.zh-CN.md",
        "tools/benchmark.ps1",
    ] {
        files.insert(
            doc.to_owned(),
            fs::read(root.join(doc)).with_context(|| format!("missing package file {doc}"))?,
        );
    }
    ensure!(
        files.keys().all(|k| k.is_ascii()),
        "package paths must use ASCII characters"
    );

    fs::create_dir_all(&out)?;
    let archive_name = format!(
        "{NAME}-{version}-{label}{}",
        if is_win { ".zip" } else { ".tar.gz" }
    );
    let archive_path = out.join(&archive_name);
    if is_win {
        let file = fs::File::create(&archive_path)?;
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, blob) in &files {
            zip.start_file(name, opts)?;
            zip.write_all(blob)?;
        }
        zip.finish()?;

        let mut verify = ZipArchive::new(fs::File::open(&archive_path)?)?;
        for (name, expected) in &files {
            let mut buf = Vec::new();
            verify.by_name(name)?.read_to_end(&mut buf)?;
            ensure!(buf == *expected, "zip verification failed for {name}");
        }
    } else {
        ensure!(
            !files[script_name].contains(&b'\r'),
            "setup.sh must use LF line endings"
        );
        let file = fs::File::create(&archive_path)?;
        let enc = GzEncoder::new(file, Compression::default());
        let mut builder = Builder::new(enc);
        for (name, blob) in &files {
            let mut header = Header::new_gnu();
            header.set_size(blob.len() as u64);
            header.set_mode(
                if name == &exe_name
                    || name == script_name
                    || (name == launcher_name && executable_launcher)
                {
                    0o755
                } else {
                    0o644
                },
            );
            header.set_cksum();
            builder.append_data(&mut header, name, Cursor::new(blob))?;
        }
        let enc = builder.into_inner()?;
        enc.finish()?;

        let dec = GzDecoder::new(fs::File::open(&archive_path)?);
        let mut verify = Archive::new(dec);
        let mut seen = BTreeMap::new();
        for entry in verify.entries()? {
            let mut entry = entry?;
            let path = entry.path()?.to_string_lossy().replace('\\', "/");
            let mode = entry.header().mode()?;
            if path == launcher_name {
                let expected = if executable_launcher { 0o755 } else { 0o644 };
                ensure!(mode & 0o777 == expected, "incorrect permissions for {path}");
            }
            let mut buf = Vec::new();
            entry.read_to_end(&mut buf)?;
            seen.insert(path, buf);
        }
        for (name, expected) in &files {
            ensure!(
                seen.get(name) == Some(expected),
                "tar verification failed for {name}"
            );
        }
    }

    let archive_bytes = fs::read(&archive_path)?;
    println!(
        "{archive_name} {} {}",
        archive_bytes.len(),
        hex::encode(Sha256::digest(&archive_bytes))
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_and_headless_packages_have_distinct_entrypoints() {
        for cpu in ["x64", "arm64", "armv7", "x86"] {
            let (file, bytes) = package_entrypoint(&format!("linux-{cpu}-musl"));
            assert_eq!(file, "CLI-ONLY.txt");
            let text = std::str::from_utf8(bytes).unwrap();
            assert!(text.contains("repo --help") && !text.contains(" ui"));
        }
        for (label, suffix) in [
            ("windows-arm64", "cmd"),
            ("macos-universal", "command"),
            ("linux-x64-gnu", "sh"),
        ] {
            let (file, bytes) = package_entrypoint(label);
            assert_eq!(file, format!("ai-chat-sync-ui.{suffix}"));
            assert!(std::str::from_utf8(bytes).unwrap().contains(" ui"));
        }
    }
}
