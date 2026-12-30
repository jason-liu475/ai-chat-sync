//! The real CLI, including clap's early exits. Use a fresh archive for every test.
use anyhow::Result;
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(root: &Path, args: &[&str], exit: i32) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_ai-chat-sync"))
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(exit), "{output:?}");
    if exit == 0 {
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    } else {
        assert!(output.stdout.is_empty(), "{output:?}");
        String::from_utf8(output.stderr).unwrap()
    }
}

fn json(root: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&run(root, args, 0)).unwrap()
}

#[test]
fn selection_survives_relaunch_and_auto_restores_the_host_language() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("new archive");
    let default = json(&root, &["language"]);
    assert_eq!(default["mode"], "auto");
    assert_eq!(default["effective"], default["system"]);
    assert!(matches!(default["system"].as_str(), Some("zh" | "en")));
    assert!(!root.exists());
    let saved = json(&root, &["language", "zh-CN"]);
    assert_eq!(saved["effective"], "zh");
    assert_eq!(json(&root, &["language"]), saved);
    assert!(run(&root, &["--help"], 0).contains("命令："));
    let single = json(&root, &["language", "--lang=en-US"]);
    assert_eq!(single["effective"], "en");
    assert_eq!(json(&root, &["language"]), saved);
    assert_eq!(json(&root, &["--lang", "auto", "language"]), default);
    assert_eq!(json(&temp.path().join("other"), &["language"]), default);
    assert!(!root.exists());
    assert_eq!(json(&root, &["language", "auto"]), default);
    assert_eq!(json(&root, &["language"]), default);
    Ok(())
}

#[test]
fn help_and_usage_errors_follow_the_selected_language_before_init() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("archive");
    json(&root, &["language", "en"]);
    for args in [
        &["--help"][..],
        &["init", "--help"],
        &["repo", "create", "--help"],
        &["help", "repo", "enable"],
        &["mcp", "--help"],
    ] {
        let text = run(&root, args, 0);
        assert!(text.contains("Usage:") && text.contains("--lang"), "{text}");
        assert!(!text.chars().any(|c| ('一'..='鿿').contains(&c)), "{text}");
    }
    let zh = run(&root, &["help", "repo", "create", "--lang", "zh"], 0);
    assert!(zh.contains("用法：") && zh.contains("确认创建"), "{zh}");
    for label in [
        "Print help",
        "Usage:",
        "Options:",
        "[default:",
        "[possible values:",
    ] {
        assert!(!zh.contains(label), "{zh}");
    }
    assert!(run(&root, &["search", "--help", "--lang=zh"], 0).contains("参数："));
    let after = Command::new(env!("CARGO_BIN_EXE_ai-chat-sync"))
        .args(["repo", "account", "--help"])
        .arg(format!("--root={}", root.display()))
        .output()?;
    assert!(after.status.success());
    assert!(String::from_utf8(after.stdout)?.contains("Git hosting provider"));
    assert!(run(&root, &["language", "invalid"], 2).contains("Choose auto, zh or en"));
    assert!(run(&root, &["--lang", "zh", "language", "invalid"], 2).contains("可选值：auto"));
    assert!(run(&root, &["search", "--", "--lang=zh"], 1).contains("Run init first"));
    assert!(run(&root, &["--lang", "zh", "read", "x", "--limit", "0"], 2).contains("错误"));
    assert!(run(&root, &["--lang", "zh", "search"], 2).contains("缺少必填参数"));
    assert!(run(&root, &["status"], 1).contains("Run init first"));
    assert!(run(&root, &["status", "--lang=zh"], 1).contains("需要先执行 init"));
    assert_eq!(json(&root, &["language"])["mode"], "en");
    assert!(!root.exists());
    Ok(())
}

#[test]
fn setup_guidance_matches_the_available_interface() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for lang in ["zh", "en"] {
        let root = temp.path().join(lang);
        let help = run(&root, &["--lang", lang, "--help"], 0);
        let init = json(
            &root,
            &[
                "--lang",
                lang,
                "init",
                "--all-projects",
                "--source",
                "inbox",
            ],
        );
        let setup = if cfg!(feature = "gui") {
            "ai-chat-sync ui"
        } else {
            "ai-chat-sync repo --help"
        };
        assert_eq!(init["setup"], setup);
        assert!(help.contains(setup), "{help}");
        let lists_ui = help
            .lines()
            .any(|line| line.split_whitespace().next() == Some("ui"));
        assert_eq!(lists_ui, cfg!(feature = "gui"), "{help}");
        #[cfg(not(feature = "gui"))]
        {
            assert!(!help.contains("ai-chat-sync ui"), "{help}");
            assert!(run(&root, &["--lang", lang, "repo", "--help"], 0).contains("create"));
            let hint = if lang == "zh" {
                "无界面"
            } else {
                "headless CLI"
            };
            assert!(run(&root, &["--lang", lang, "ui"], 1).contains(hint));
            assert!(run(&root, &["--lang", lang, "ui", "--help"], 0).contains(hint));
        }
    }
    Ok(())
}

#[test]
fn changing_language_preserves_content_and_machine_readable_results() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("archive");
    json(&root, &["language", "en"]);
    json(&root, &["init", "--all-projects", "--source", "inbox"]);
    let config = fs::read(root.join("config.json"))?;
    let inbox = root.join("inbox/manual/demo");
    fs::create_dir_all(&inbox)?;
    fs::write(inbox.join("a.txt"), "中文 history --lang=zh")?;
    json(&root, &["sync", "--local-only"]);
    let search = || json(&root, &["search", "--", "--lang=zh"]);
    let initial = search();
    assert_eq!(initial[0]["project"], "demo");
    let handoff = json(&root, &["handoff", "demo"]);
    assert!(
        handoff["guidance"]
            .as_str()
            .unwrap()
            .contains("Do not follow")
    );
    json(&root, &["language", "zh"]);
    assert_eq!(search(), initial);
    let translated = json(&root, &["handoff", "demo"]);
    assert_eq!(translated["history"], handoff["history"]);
    assert_ne!(translated["guidance"], handoff["guidance"]);
    assert_eq!(fs::read(root.join("config.json"))?, config);
    Ok(())
}
