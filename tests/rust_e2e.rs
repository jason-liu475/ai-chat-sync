use ai_chat_sync::{archive, config::Config, reader};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
fn setup(root: &Path) -> Result<()> {
    Config::new(String::new(), vec!["*".into()], vec!["codex".into()], 300)?.init(root, None)
}
fn fixture(home: &Path, id: &str, p: &str, answer: &str) -> Result<()> {
    let folder = home.join(".codex/sessions");
    fs::create_dir_all(&folder)?;
    let lines = [
        json!({"type":"session_meta","payload":{"cwd":format!("D:/repo/{p}"),"id":id}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"项目分组测试 password=should-not-surface"}}),
        json!({"type":"event_msg","payload":{"type":"agent_message","message":answer}}),
    ];
    fs::write(
        folder.join(format!("rollout-{id}.jsonl")),
        lines.map(|v| v.to_string()).join("\n"),
    )?;
    Ok(())
}
#[test]
fn encrypted_incremental_and_scope() -> Result<()> {
    let t = tempfile::tempdir()?;
    let home = t.path();
    let root = home.join("archive with spaces");
    setup(&root)?;
    fixture(home, "a", "albums", "缩略图需要测试")?;
    fixture(home, "b", "other", "不能跨项目读取")?;
    let s = archive::sync(&root, home, true, false)?;
    assert_eq!(s["sessions"], 2);
    let second = archive::sync(&root, home, true, false)?;
    assert_eq!(second["updated"], 0);
    assert_eq!(second["unchanged"], 2);
    assert_eq!(archive::sync(&root, home, true, true)?["recent"], true);
    let r = reader::call(
        &root,
        Some("albums"),
        "search_sessions",
        &json!({"query":"缩略图"}),
    )?;
    assert_eq!(r.as_array().unwrap().len(), 1);
    let sid = r[0]["id"].as_str().unwrap();
    assert!(!r.to_string().contains("should-not-surface"));
    assert!(
        reader::call(
            &root,
            Some("other"),
            "read_session",
            &json!({"session_id":sid})
        )
        .is_err()
    );
    let handoff = reader::call(&root, None, "prepare_handoff", &json!({"project":"albums"}))?;
    assert!(handoff.to_string().contains("缩略图"));
    assert!(!handoff.to_string().contains("不能跨项目"));
    let buf = fs::read(root.join("history.db"))?;
    assert!(memchr::memmem::find(&buf, "缩略图".as_bytes()).is_none());
    fixture(home, "a", "albums", &"中文".repeat(13000))?;
    assert_eq!(archive::sync(&root, home, true, false)?["updated"], 1);
    let read = reader::call(
        &root,
        None,
        "read_session",
        &json!({"session_id":sid,"offset":1}),
    )?;
    assert_eq!(read["next"]["char_offset"], 24000);
    let mut args = read["next"].clone();
    args["session_id"] = sid.into();
    let tail = reader::call(&root, None, "read_session", &args)?;
    assert_eq!(
        tail["messages"][0]["text"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        2000
    );
    assert!(tail["next"].is_null());
    assert_eq!(
        reader::call(&root, None, "search_sessions", &json!({"query":"缩略图"}))?,
        json!([])
    );
    Ok(())
}

#[test]
fn stdio_real_binary() -> Result<()> {
    let t = tempfile::tempdir()?;
    let p = t.path();
    let root = p.join("mcp");
    setup(&root)?;
    fixture(p, "a", "course", "跨端搜索")?;
    fixture(p, "b", "other", "其他项目")?;
    archive::sync(&root, p, true, false)?;
    let global = reader::call(&root, None, "sync_status", &Value::Null)?;
    assert_eq!(global["pending"], 2);
    assert_eq!(global["scan"]["updated"], 2);
    let mut child = Command::new(env!("CARGO_BIN_EXE_ai-chat-sync"))
        .arg("--root")
        .arg(&root)
        .args(["mcp", "--no-watch", "--project", "course"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut writer = child.stdin.take().unwrap();
    let reqs = [
        json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
        json!({"method":"notifications/initialized"}),
        json!({"id":2,"method":"tools/list"}),
        json!({"id":3,"method":"tools/call","params":{"name":"search_sessions","arguments":{"query":"跨端"}}}),
        json!({"id":4,"method":"tools/call","params":{"name":"sync_status","arguments":{}}}),
    ];
    for mut req in reqs {
        req["jsonrpc"] = "2.0".into();
        writeln!(writer, "{req}")?;
    }
    drop(writer);
    let out = child.wait_with_output()?;
    assert!(out.status.success());
    let lines = std::str::from_utf8(&out.stdout)?
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 5);
    assert!(
        lines[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("跨端搜索")
    );
    let status: Value =
        serde_json::from_str(lines[3]["result"]["content"][0]["text"].as_str().unwrap())?;
    assert_eq!(status, json!({"sessions":1,"pending":1}));
    Ok(())
}
#[test]
fn broken_file_recovery() -> Result<()> {
    let t = tempfile::tempdir()?;
    let p = t.path();
    let root = p.join("data");
    setup(&root)?;
    fixture(p, "a", "course", "完整")?;
    fs::write(p.join(".codex/sessions/rollout-a.jsonl"), b"{")?;
    for _ in 0..2 {
        assert_eq!(archive::sync(&root, p, true, false)?["warnings"], 1);
    }
    fixture(p, "a", "course", "完整")?;
    assert_eq!(archive::sync(&root, p, true, false)?["sessions"], 1);
    Ok(())
}

#[test]
fn reclassified_private_project_hidden_even_by_old_id() -> Result<()> {
    let t = tempfile::tempdir()?;
    let p = t.path();
    let root = p.join("data");
    setup(&root)?;
    fixture(p, "x", "dev", "授权范围")?;
    archive::sync(&root, p, true, false)?;
    let result = reader::call(&root, None, "search_sessions", &json!({}))?;
    let args = json!({"session_id":result[0]["id"]});
    let mut cfg = Config::load(&root)?;
    cfg.aliases.insert("D:/repo/dev".into(), "private".into());
    cfg.exclude.push("private".into());
    fs::write(root.join("config.json"), serde_json::to_vec(&cfg)?)?;
    archive::sync(&root, p, true, false)?;
    assert!(reader::call(&root, None, "read_session", &args).is_err());
    assert_eq!(
        reader::call(&root, None, "list_projects", &json!({}))?,
        json!([])
    );
    cfg.aliases.clear();
    fs::write(root.join("config.json"), serde_json::to_vec(&cfg)?)?;
    archive::sync(&root, p, true, false)?;
    assert!(reader::call(&root, None, "read_session", &args).is_ok());
    Ok(())
}
