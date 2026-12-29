use anyhow::Result;
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

fn cli(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_ai-chat-sync"));
    cmd.arg("--root").arg(root);
    cmd
}

fn run(root: &Path, args: &[&str]) -> Result<Value> {
    let out = cli(root).args(args).arg("--compact").output()?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::str::from_utf8(&out.stdout)?.lines().count(), 1);
    Ok(serde_json::from_slice(&out.stdout)?)
}

#[test]
fn cli_search_read_and_handoff_in_isolated_inbox() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("temporary archive");
    run(&root, &["init", "--source", "inbox", "--all-projects"])?;
    let folder = root.join("inbox/manual/photos");
    fs::create_dir_all(&folder)?;
    let chats = json!([
        {"id":"id-1","messages":[
            {"role":"user","text":"如何备份照片？"},
            {"role":"assistant","text":format!("{}末段","本地".repeat(12000))}
        ]},
        {"id":"id-2","messages":[{"role":"user","text":"检查照片格式"}]}
    ]);
    fs::write(
        folder.join("session-export.json"),
        serde_json::to_vec(&chats)?,
    )?;
    assert_eq!(run(&root, &["sync", "--local-only"])?["sessions"], 2);
    let results = run(&root, &["search", "照片", "--project", "photos"])?;
    assert_eq!(results.as_array().unwrap().len(), 2);
    let tail = run(&root, &["search", "照片", "--offset", "1", "--limit", "1"])?;
    assert_eq!(tail[0], results[1]);

    let matches = run(&root, &["search", "备份"])?;
    let id = matches[0]["id"].as_str().unwrap();
    let first = run(&root, &["read", id, "--limit", "1"])?;
    assert_eq!(first["messages"][0]["text"], "如何备份照片？");
    assert_eq!(first["next"], json!({"offset":1,"char_offset":0}));
    let page = run(&root, &["read", id, "--offset", "1"])?;
    assert_eq!(page["next"], json!({"offset":1,"char_offset":24000}));
    let last = run(
        &root,
        &["read", id, "--offset", "1", "--char-offset", "24000"],
    )?;
    assert_eq!(last["messages"][0]["text"], "末段");
    assert_eq!(last["next"], Value::Null);

    let handoff = run(
        &root,
        &["handoff", "photos", "--query", "备份", "--limit", "1"],
    )?;
    assert_eq!(handoff["history"][0]["id"], id);
    assert_eq!(
        handoff["history"][0]["evidence"][0]["text"],
        "如何备份照片？"
    );
    assert!(!handoff.to_string().contains("检查照片格式"));
    Ok(())
}

#[test]
fn cli_rejects_invalid_pagination_before_accessing_archive() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("empty");
    for args in [
        ["read", "invalid", "--limit", "0"],
        ["read", "invalid", "--limit", "101"],
        ["read", "invalid", "--offset", "-1"],
        ["handoff", "project", "--limit", "6"],
    ] {
        let out = cli(&root).args(args).output()?;
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
    }
    assert!(!root.exists());
    Ok(())
}
