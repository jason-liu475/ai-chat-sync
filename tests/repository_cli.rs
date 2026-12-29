//! Offline CLI checks never use the credential manager or a real Git remote.
use anyhow::Result;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn cli(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ai-chat-sync"));
    cmd.arg("--root").arg(root).arg("--compact");
    cmd
}

#[test]
fn saves_existing_address_and_shows_it_offline_without_exposing_it_to_doctor() -> Result<()> {
    let home = tempfile::tempdir()?;
    let path = home.path().join("repository settings");
    let git = "git@gitlab.com:personal/archive/history.git";
    let run = |args: &[&str]| -> Result<Value> {
        let out = cli(&path).args(args).output()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(serde_json::from_slice(&out.stdout)?)
    };
    assert_eq!(run(&["repo"])?["state"], "uninitialized");
    assert!(!path.exists());
    let init = run(&[
        "init",
        "--project",
        "demo",
        "--source",
        "inbox",
        "--remote",
        git,
    ])?;
    let saved = run(&["repo", "show"])?;
    assert_eq!(saved["repository"], init["repository"]);
    assert_eq!(saved["repository"]["remote"], git);
    assert_eq!(
        saved["repository"]["web_url"],
        "https://gitlab.com/personal/archive/history"
    );
    assert_eq!(saved["state"], "configured");
    assert!(!run(&["doctor"])?.to_string().contains("personal/archive"));
    assert!(!path.join("mirror.git").exists());
    Ok(())
}

#[test]
fn create_and_enable_require_confirmation_and_cannot_override_current_address() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let cfg = ai_chat_sync::config::Config::new(String::new(), vec!["*".into()], vec![], 300)?;
    cfg.init(root, None)?;
    let file = root.join("config.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&file)?)?;
    let remote = "https://gitee.com/user/chat.git";
    data["pending_remote"] = json!(remote);
    fs::write(&file, serde_json::to_vec(&data)?)?;
    let before = fs::read(&file)?;
    for args in [
        vec!["repo", "enable", remote],
        vec![
            "repo",
            "enable",
            "https://gitee.com/other/repo",
            "--confirm",
        ],
        vec![
            "repo",
            "create",
            "--provider",
            "github",
            "--account",
            "demo",
        ],
        vec![
            "repo",
            "create",
            "--provider",
            "gitee",
            "--account",
            "demo",
            "--confirm",
        ],
    ] {
        let out = cli(root).args(args).output()?;
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert_eq!(before, fs::read(&file)?);
    }
    let out = cli(root).args(["repo", "discard", remote]).output()?;
    assert!(out.status.success());
    let status: Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(status["state"], "local");
    assert!(status["repository"].is_null());
    Ok(())
}
