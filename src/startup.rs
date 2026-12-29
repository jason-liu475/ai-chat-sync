//! Optional per-user login. Registration never includes tokens or invokes a shell.
use crate::i18n::tr;
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::path::Path;

fn key(root: &str) -> String {
    let id = Sha256::digest(root.as_bytes());
    format!("local.ai-chat-sync.rust.{}", hex::encode(&id[..10]))
}

#[derive(Debug, Eq, PartialEq)]
enum Action {
    Add,
    Delete,
    Keep,
}

fn plan<T: Eq>(old: Option<&[T]>, expected: &[T], enable: bool) -> Result<Action> {
    ensure!(
        old.is_none_or(|v| v == expected),
        tr(
            "已有同名登录项，内容与本程序不符，未修改。",
            "Another startup item uses the same name. It was left unchanged."
        )
    );
    Ok(match (old.is_some(), enable) {
        (false, true) => Action::Add,
        (true, false) => Action::Delete,
        _ => Action::Keep,
    })
}

fn normalized(p: &Path) -> Result<&str> {
    let s = p.to_str().context(tr(
        "登录路径需可表示为 UTF-8",
        "The startup path must be valid UTF-8.",
    ))?;
    ensure!(
        !s.chars().any(|c| c.is_control()),
        tr(
            "路径不能包含控制字符。",
            "Paths cannot contain control characters."
        )
    );
    Ok(s)
}

pub fn configure(root: &Path, enable: bool) -> Result<String> {
    let exe = std::env::current_exe()?;
    let root = std::path::absolute(root)?;
    let exe = normalized(&exe)?;
    let root = normalized(&root)?;
    #[cfg(windows)]
    windows(&key(&root.to_lowercase()), &windows_cmd(exe, root)?, enable)?;
    #[cfg(target_os = "macos")]
    macos(&key(root), exe, root, enable)?;
    #[cfg(target_os = "linux")]
    linux(&key(root), exe, root, enable)?;
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        ensure!(
            cfg!(any(
                target_os = "freebsd",
                target_os = "openbsd",
                target_os = "netbsd",
                target_os = "dragonfly",
                target_os = "illumos",
                target_os = "solaris"
            )),
            tr(
                "当前平台尚不支持登录自启，请运行 watch。",
                "Automatic startup is unavailable on this platform. Run watch instead."
            )
        );
        desktop(&key(root), exe, root, enable)?;
    }
    Ok(if enable {
        tr(
            "已配置当前用户自启，下次登录时启动同步。",
            "Sync will start the next time this user signs in.",
        )
    } else {
        tr(
            "已移除当前用户的登录项。",
            "The startup item was removed for this user.",
        )
    }
    .to_owned())
}

#[cfg(any(windows, test))]
fn windows_cmd(exe: &str, root: &str) -> Result<Vec<u16>> {
    // Explorer invokes the program directly, never cmd.exe or PowerShell.
    ensure!(
        !exe.contains('"') && !root.contains('"'),
        tr("无效的 Windows 路径。", "Invalid Windows path.")
    );
    let trailing = root.len() - root.trim_end_matches('\\').len();
    let line = format!("\"{exe}\" --root \"{root}{}\" watch", "\\".repeat(trailing));
    let wide: Vec<u16> = line.encode_utf16().chain([0]).collect();
    ensure!(
        wide.len() <= 260,
        tr(
            "Windows 登录项过长，请缩短安装路径。",
            "The Windows startup command is too long. Use a shorter installation path."
        )
    );
    Ok(wide)
}

#[cfg(windows)]
fn windows(name: &str, cmd: &[u16], enable: bool) -> Result<()> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::*;
    let run = windows_sys::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut data = [0u16; 261];
    let mut length = std::mem::size_of_val(&data) as u32;
    // SAFETY: name/run are NUL terminated and all buffers stay alive for the call.
    // Reject a different registry type or a longer command rather than replacing it.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            run,
            name.as_ptr(),
            RRF_RT_REG_SZ | RRF_NOEXPAND,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut length,
        )
    };
    let old = match result {
        ERROR_FILE_NOT_FOUND => None,
        ERROR_SUCCESS if length.is_multiple_of(2) => Some(&data[..length as usize / 2]),
        _ => return Err(std::io::Error::from_raw_os_error(result as i32).into()),
    };
    let rc = match plan(old, cmd, enable)? {
        Action::Keep => return Ok(()),
        // SAFETY: cmd is NUL terminated and the supplied size is in bytes.
        Action::Add => unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                run,
                name.as_ptr(),
                REG_SZ,
                cmd.as_ptr().cast(),
                std::mem::size_of_val(cmd) as u32,
            )
        },
        // SAFETY: both names are NUL terminated. Only the matching value is removed.
        Action::Delete => unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, run, name.as_ptr()) },
    };
    if rc != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(rc as i32).into());
    }
    Ok(())
}

#[cfg(any(not(windows), test))]
fn install_file(
    path: &Path,
    content: &str,
    enable: bool,
    mut service: impl FnMut(bool) -> Result<()>,
) -> Result<()> {
    use std::fs;
    use std::io::Write;
    let old = match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.len() <= 65536,
                tr(
                    "已有登录项不是普通文件或过大，未修改。",
                    "The existing startup item is too large or is not a regular file. It was left unchanged."
                )
            );
            Some(fs::read(path)?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    match plan(old.as_deref(), content.as_bytes(), enable)? {
        Action::Add => {
            let parent = path
                .parent()
                .context(tr("登录目录不存在", "Startup directory not found."))?;
            fs::create_dir_all(parent)?;
            let mut staged = tempfile::NamedTempFile::new_in(parent)?;
            staged.write_all(content.as_bytes())?;
            staged.persist_noclobber(path)?;
            if let Err(e) = service(true) {
                if fs::read(path)? == content.as_bytes() {
                    fs::remove_file(path)?;
                }
                return Err(e);
            }
        }
        Action::Delete => {
            service(false)?;
            fs::remove_file(path)?;
        }
        Action::Keep if enable => service(true)?,
        Action::Keep => {}
    }
    Ok(())
}

#[cfg(any(all(not(windows), not(target_os = "macos")), test))]
fn desktop_entry(exe: &str, root: &str) -> Result<String> {
    // XDG first decodes string escapes, then unquotes Exec arguments. No shell.
    fn quote(s: &str) -> String {
        let mut arg = String::from("\"");
        for ch in s.chars() {
            match ch {
                '\\' => arg.push_str(r"\\\\"),
                '"' | '$' | '\x60' => {
                    arg.push_str(r"\\");
                    arg.push(ch);
                }
                '%' => arg.push_str("%%"),
                _ => arg.push(ch),
            }
        }
        arg.push('"');
        arg
    }
    ensure!(
        !exe.contains('='),
        tr(
            "XDG 启动程序的路径不能包含等号。",
            "The XDG startup executable path cannot contain an equals sign."
        )
    );
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=AI Chat Sync\nExec={} --root {} watch\nTerminal=false\n",
        quote(exe),
        quote(root)
    ))
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn desktop(name: &str, exe: &str, root: &str, enable: bool) -> Result<()> {
    let path = dirs::config_dir()
        .context(tr(
            "找不到用户配置目录",
            "Cannot find the user configuration directory.",
        ))?
        .join("autostart")
        .join(format!("{name}.desktop"));
    install_file(&path, &desktop_entry(exe, root)?, enable, |_| Ok(()))
}

#[cfg(any(target_os = "macos", test))]
fn plist(name: &str, exe: &str, root: &str) -> String {
    fn esc(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{name}</string>
<key>ProgramArguments</key><array><string>{}</string><string>--root</string><string>{}</string><string>watch</string></array>
<key>RunAtLoad</key><true/>
<key>ProcessType</key><string>Background</string>
</dict></plist>
"#,
        esc(exe),
        esc(root)
    )
}

#[cfg(target_os = "macos")]
fn macos(name: &str, exe: &str, root: &str, enable: bool) -> Result<()> {
    use std::process::Command;
    let path = dirs::home_dir()
        .context(tr("找不到用户主目录", "Cannot find the home directory."))?
        .join("Library/LaunchAgents")
        .join(format!("{name}.plist"));
    install_file(&path, &plist(name, exe, root), enable, |start| {
        if !start {
            let uid = Command::new("/usr/bin/id").arg("-u").output()?;
            let uid = std::str::from_utf8(&uid.stdout)?.trim().parse::<u32>()?;
            let target = format!("gui/{uid}/{name}");
            if Command::new("/bin/launchctl")
                .args(["print", &target])
                .output()?
                .status
                .success()
            {
                ensure!(
                    Command::new("/bin/launchctl")
                        .args(["bootout", &target])
                        .output()?
                        .status
                        .success(),
                    tr("无法停止 LaunchAgent。", "Cannot stop the LaunchAgent.")
                );
            }
        }
        Ok(())
    })
}

#[cfg(any(target_os = "linux", test))]
fn unit(exe: &str, root: &str) -> String {
    fn quote(s: &str) -> String {
        format!(
            "\"{}\"",
            s.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('%', "%%")
                .replace('$', "$$")
        )
    }
    format!(
        "[Unit]\nDescription=AI Chat Sync\n\n[Service]\nExecStart={} --root {} watch\nRestart=on-failure\nRestartSec=60\nUMask=0077\n\n[Install]\nWantedBy=default.target\n",
        quote(exe),
        quote(root)
    )
}

#[cfg(target_os = "linux")]
fn linux(name: &str, exe: &str, root: &str, enable: bool) -> Result<()> {
    let filename = format!("{name}.service");
    let config = dirs::config_dir().context(tr(
        "找不到用户配置目录",
        "Cannot find the user configuration directory.",
    ))?;
    let path = config.join("systemd/user").join(&filename);
    // Keep managing an existing login item after a change of desktop or init system.
    let xdg = config.join("autostart").join(format!("{name}.desktop"));
    if !path.try_exists()? && (xdg.try_exists()? || !Path::new("/run/systemd/system").is_dir()) {
        return desktop(name, exe, root, enable);
    }
    install_file(&path, &unit(exe, root), enable, |start| {
        let mut cmd = std::process::Command::new("systemctl");
        cmd.arg("--user");
        if start {
            cmd.arg("enable");
        } else {
            cmd.args(["disable", "--now"]);
        }
        ensure!(
            cmd.arg(&filename).output()?.status.success(),
            tr(
                "无法管理 systemd 用户服务，请检查用户登录环境。",
                "Cannot manage the systemd user service. Check the current login session."
            )
        );
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_command_and_ownership() {
        assert_ne!(key("a"), key("b"));
        let wide = windows_cmd(r"C:\a b\tool.exe", r"D:\资料\").unwrap();
        assert_eq!(
            String::from_utf16(&wide[..wide.len() - 1]).unwrap(),
            r#""C:\a b\tool.exe" --root "D:\资料\\" watch"#
        );
        assert_eq!(plan(None, &wide, true).unwrap(), Action::Add);
        assert_eq!(plan(Some(&wide), &wide, true).unwrap(), Action::Keep);
        assert_eq!(plan(Some(&wide), &wide, false).unwrap(), Action::Delete);
        assert!(plan(Some(&[1]), &wide, false).is_err());
        assert!(plan(Some(&[1]), &wide, true).is_err());
        assert!(windows_cmd("exe", &"x".repeat(300)).is_err());
        assert!(normalized(Path::new("test\nbad")).is_err());
    }

    #[test]
    fn desktop_entry_escapes_both_layers_without_shell_interpolation() {
        let entry = desktop_entry("/opt/my app/bin", "/tmp/photos$\"%\\").unwrap();
        assert!(entry.contains(r#"Exec="/opt/my app/bin" --root "/tmp/photos\\$\\"%%\\\\" watch"#));
        assert!(desktop_entry("/invalid=exe", "/data").is_err());
    }

    #[test]
    fn unix_rendering_and_mock_service() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("sample.service");
        let body = unit("/a b/c", "/a%d/$HOME");
        assert!(body.contains(r#""/a b/c" --root "/a%%d/$$HOME" watch"#));
        assert!(plist("demo", "/a&b", "/<data>").contains("&lt;data&gt;"));
        assert!(install_file(&file, &body, true, |_| anyhow::bail!("fail")).is_err());
        assert!(!file.exists());
        install_file(&file, &body, true, |add| {
            assert!(add);
            Ok(())
        })
        .unwrap();
        assert!(install_file(&file, "other", false, |_| panic!()).is_err());
        install_file(&file, &body, false, |add| {
            assert!(!add);
            Ok(())
        })
        .unwrap();
        assert!(!file.exists());
    }
}
