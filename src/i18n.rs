//! Device-local language selection shared by the CLI and all loopback workers.
//! The preference lives beside the vault so first-run setup can save it without
//! making the destination nonempty or moving it during a restore.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fmt, fs,
    io::Write,
    path::{Path, PathBuf},
    str::FromStr,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    Auto,
    Zh,
    En,
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Auto => "auto",
            Self::Zh => "zh",
            Self::En => "en",
        })
    }
}

impl FromStr for Mode {
    type Err = &'static str;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let normalized = s.trim().to_ascii_lowercase();
        let mut parts = normalized.split(['-', '_']);
        let mode = match parts.next() {
            Some("auto" | "system") if parts.next().is_none() => return Ok(Self::Auto),
            Some("zh") => Self::Zh,
            Some("en") => Self::En,
            _ => return Err(invalid_mode()),
        };
        if parts.all(|p| (2..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
        {
            Ok(mode)
        } else {
            Err(invalid_mode())
        }
    }
}

fn invalid_mode() -> &'static str {
    tr("请选择 auto、zh 或 en。", "Choose auto, zh or en.")
}

// A program invocation serves one vault. The HTTP handler runs on scoped
// worker threads, so thread-local settings would be lost on every request.
static ACTIVE: AtomicU8 = AtomicU8::new(Mode::Auto as u8);
static SYSTEM: OnceLock<Mode> = OnceLock::new();
static OVERRIDDEN: AtomicBool = AtomicBool::new(false);

fn active() -> Mode {
    match ACTIVE.load(Ordering::Relaxed) {
        n if n == Mode::Zh as u8 => Mode::Zh,
        n if n == Mode::En as u8 => Mode::En,
        _ => Mode::Auto,
    }
}

#[cfg(any(not(windows), test))]
fn locale_mode(s: &str) -> Mode {
    let code = s
        .trim()
        .split(['-', '_', '.', '@', ':'])
        .next()
        .unwrap_or("");
    if code.eq_ignore_ascii_case("zh") {
        Mode::Zh
    } else {
        Mode::En
    }
}

#[cfg(windows)]
fn detect() -> Mode {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: This kernel32 call takes no pointers and returns the user's UI LANGID.
    let lang = unsafe { GetUserDefaultUILanguage() };
    if lang & 0x03ff == 0x04 {
        Mode::Zh
    } else {
        Mode::En
    }
}

#[cfg(not(windows))]
fn detect() -> Mode {
    #[cfg(target_os = "macos")]
    {
        // Finder launches need not inherit the interactive shell's locale.
        if let Ok(out) = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
            && out.status.success()
            && let Ok(list) = std::str::from_utf8(&out.stdout)
            && let Some(first) = list
                .split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '"' | ','))
                .find(|token| !token.is_empty())
        {
            return locale_mode(first);
        }
    }
    ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|s| !s.trim().is_empty()))
        .map_or(Mode::En, |v| locale_mode(&v))
}

fn system() -> Mode {
    *SYSTEM.get_or_init(detect)
}
fn effective(m: Mode) -> Mode {
    if m == Mode::Auto { system() } else { m }
}

pub fn is_zh() -> bool {
    effective(active()) == Mode::Zh
}
pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if is_zh() { zh } else { en }
}

pub(crate) fn status() -> Value {
    let mode = active();
    json!({"mode":mode.to_string(),"system":system().to_string(),"effective":effective(mode).to_string()})
}

fn preference(root: &Path) -> Option<PathBuf> {
    let mut file = root.file_name()?.to_owned();
    file.push(".language");
    Some(root.with_file_name(file))
}

fn read(path: &Path) -> Option<Mode> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > 32 {
        return None;
    }
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

pub fn activate(root: &Path, override_mode: Option<Mode>) -> Value {
    OVERRIDDEN.store(override_mode.is_some(), Ordering::Relaxed);
    let selected = override_mode
        .or_else(|| preference(root).and_then(|p| read(&p)))
        .unwrap_or(Mode::Auto);
    ACTIVE.store(selected as u8, Ordering::Relaxed);
    status()
}

/// A CLI change takes effect on the next settings reload. A temporary
/// --lang remains in effect until the user saves a choice in the page.
pub(crate) fn refresh(root: &Path) -> Value {
    if OVERRIDDEN.load(Ordering::Relaxed) {
        status()
    } else {
        activate(root, None)
    }
}

fn persist(root: &Path, mode: Mode) -> Result<()> {
    let path = preference(root).context(tr(
        "无法确定语言设置文件位置。",
        "Cannot locate the language preference file.",
    ))?;
    let folder = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if path.try_exists()? || path.is_symlink() {
        ensure!(
            read(&path).is_some(),
            tr(
                "语言设置文件异常，未覆盖。",
                "The preference file is invalid and was left untouched."
            )
        );
    }
    fs::create_dir_all(folder)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    writeln!(temp, "{mode}")?;
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

pub fn save(root: &Path, mode: Mode) -> Result<Value> {
    persist(root, mode).context(tr(
        "无法保存语言偏好，请检查资料库上级目录权限和语言文件。",
        "Could not save the language. Check permissions on the preference file and the archive's parent directory.",
    ))?;
    Ok(activate(root, None))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn variants_and_fallback() {
        for s in ["zh", "zh-CN", "ZH_hant_TW", "zh_TW.UTF-8", "zh:en"] {
            assert_eq!(locale_mode(s), Mode::Zh);
        }
        for s in ["en", "en-US", "fr_FR", "C.UTF-8", "", "zhx"] {
            assert_eq!(locale_mode(s), Mode::En);
        }
        for s in ["zh", "zh-CN", "ZH_hant_TW"] {
            assert_eq!(s.parse(), Ok(Mode::Zh));
        }
        for s in ["en", "en-US", "EN_uk"] {
            assert_eq!(s.parse(), Ok(Mode::En));
        }
        for s in ["zh-", "fr", "en@", "zh/../en", "auto-en", ""] {
            assert!(s.parse::<Mode>().is_err());
        }
    }
    #[test]
    fn preference_before_init_and_after_replacement() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config with spaces").join("vault");
        let pref = preference(&path).unwrap();
        persist(&path, Mode::En)?;
        assert_eq!(read(&pref), Some(Mode::En));
        assert!(!path.exists());
        fs::create_dir(&path)?;
        fs::write(path.join("config.json"), "unrelated")?;
        persist(&path, Mode::Auto)?;
        assert_eq!(read(&pref), Some(Mode::Auto));
        assert_eq!(fs::read_to_string(path.join("config.json"))?, "unrelated");
        fs::write(&pref, "other file")?;
        assert!(persist(&path, Mode::Zh).is_err());
        assert_eq!(fs::read_to_string(pref)?, "other file");
        Ok(())
    }
}
