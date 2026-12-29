//! Synthetic fixtures, no per-user paths or databases.
use super::*;
use rusqlite::Connection;
use serde_json::json;
use tempfile::TempDir;

#[derive(Default)]
struct Collector {
    docs: Vec<Session>,
    warnings: Vec<String>,
    skip: Vec<String>,
    visited: Vec<String>,
    groups: Vec<(String, Vec<String>)>,
    fail: bool,
}
impl Sink for Collector {
    fn unchanged(&mut self, path: &Path, _source: &str) -> Result<bool> {
        self.visited.push(name(path).into());
        Ok(self.skip.iter().any(|s| s == name(path)))
    }
    fn unchanged_group(&mut self, group: &str, members: &[(&Path, &Metadata)]) -> Result<bool> {
        self.groups.push((
            group.into(),
            members.iter().map(|(p, _)| name(p).to_owned()).collect(),
        ));
        Ok(self.skip.iter().any(|s| s == group))
    }
    fn emit(&mut self, doc: Session) -> Result<()> {
        ensure!(!self.fail, "write failure");
        self.docs.push(doc);
        Ok(())
    }
    fn warn(&mut self, reason: &str) {
        self.warnings.push(reason.to_owned());
    }
}
fn put(home: &TempDir, name: &str, content: impl AsRef<[u8]>) -> std::path::PathBuf {
    let path = home.path().join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, content).unwrap();
    path
}
fn read(home: &TempDir, mut c: Collector) -> Collector {
    scan(
        home.path(),
        &LAYOUTS.iter().map(|p| p.0.to_owned()).collect::<Vec<_>>(),
        &mut c,
    )
    .unwrap();
    assert!(!format!("{:?}{:?}", c.docs, c.warnings).contains("PRIVATE"));
    c
}
fn check(home: &TempDir, expected: &[&str]) -> Session {
    let mut result = read(home, Collector::default());
    assert_eq!(result.warnings, Vec::<String>::new());
    assert_eq!(result.docs.len(), 1);
    let doc = result.docs.pop().unwrap();
    assert_eq!(
        doc.messages
            .iter()
            .map(|m| m.text.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    doc
}
#[test]
fn source_presence_matches_supported_platforms_without_reading_data() {
    let home = TempDir::new().unwrap();
    assert!(!source_present(home.path(), "unknown"));
    for (source, relative) in [
        (
            "cursor",
            "Library/Application Support/Cursor/User/globalStorage/state.vscdb",
        ),
        ("cursor", ".config/Cursor/User/globalStorage/state.vscdb"),
        (
            "cursor",
            "AppData/Roaming/Cursor/User/globalStorage/state.vscdb",
        ),
        ("codex", ".codex/archived_sessions/rollout-a.jsonl"),
        ("claude", ".claude/projects/work/demo.jsonl"),
        ("gemini", ".gemini/tmp/work/chats/session-1.json"),
        ("opencode", ".local/share/opencode/opencode.db"),
    ] {
        let home = TempDir::new().unwrap();
        assert!(!source_present(home.path(), source));
        put(&home, relative, b"contents do not matter");
        assert!(source_present(home.path(), source), "{source} {relative}");
    }
}
#[test]
fn xdg_paths_are_scoped_to_home_and_do_not_interpret_globs() {
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    let layout = |p: &Path| xdg_layout(home, p, ".config/", "Cursor/test");
    assert_eq!(
        layout(&home.join("custom/XDG Config")).as_deref(),
        Some("custom/XDG Config/Cursor/test")
    );
    for path in [
        home.join("../escape"),
        home.join(".config"),
        home.join("wild*card"),
        home.parent().unwrap().to_owned(),
        PathBuf::from("relative"),
    ] {
        assert!(layout(&path).is_none());
    }
}
#[cfg(unix)]
#[test]
fn unix_symlinks_are_ignored_and_literal_backslashes_survive_sqlite_uris() -> Result<()> {
    let home = TempDir::new()?;
    let external = TempDir::new()?;
    put(&external, "sessions/rollout-private.jsonl", b"PRIVATE");
    std::os::unix::fs::symlink(external.path(), home.path().join(".codex"))?;
    assert!(!source_present(home.path(), "codex"));
    let result = read(&home, Collector::default());
    assert!(result.visited.is_empty() && result.warnings.is_empty());

    let path = put(&home, r".cursor/chats/a\b#%?/s/store.db", b"");
    let db = Connection::open(path)?;
    db.execute_batch("CREATE TABLE meta(key,value); CREATE TABLE blobs(id,data);")?;
    db.execute(
        "INSERT INTO meta VALUES ('0',?1)",
        [hex::encode(br#"{"latestRootBlobId":"root"}"#)],
    )?;
    let mut root = vec![10, 32];
    root.extend([1u8; 32]);
    db.execute("INSERT INTO blobs VALUES ('root',?1)", [root])?;
    db.execute(
        "INSERT INTO blobs VALUES (?1,?2)",
        [
            hex::encode([1u8; 32]),
            json!({"role":"user","content":"ok"}).to_string(),
        ],
    )?;
    drop(db);
    assert_eq!(check(&home, &["ok"]).project, r"a\b#%?");
    Ok(())
}
fn log(rows: &[Value]) -> Vec<u8> {
    let mut data = Vec::new();
    for row in rows {
        serde_json::to_writer(&mut data, row).unwrap();
        data.push(b'\n');
    }
    data
}
fn event(kind: &str, body: &str) -> Value {
    json!({"type":"event_msg","payload":{"type":kind,"message":body}})
}

const ID: &str = "01940000-1111-7444-a555-555555555555";
const SEG: &str = "01950000-6666-7777-b888-999999999999";
fn timed(kind: &str, text: &str, second: u8) -> Value {
    let mut msg = event(kind, text);
    msg["timestamp"] = json!(format!("2026-11-10T13:02:{second:02}Z"));
    msg
}
#[test]
fn codex_segments_across_archives_prefer_message_time_and_deduplicate() {
    let home = TempDir::new().unwrap();
    let meta = json!({"type":"session_meta","payload":{"id":ID,"cwd":"/repo"}});
    let first = format!("rollout-2026-11-10T13-02-00-{ID}.jsonl.zst");
    let next = format!("rollout-2026-11-10T13-02-04-{ID}_{SEG}.jsonl");
    // The archive is discovered last even though it contains the first turn.
    put(
        &home,
        &format!(".codex/sessions/2026/11/10/{next}"),
        log(&[
            meta.clone(),
            timed("agent_message", "start", 2),
            timed("agent_message", "done", 6),
            timed("agent_message", "progress", 4),
        ]),
    );
    let compressed = zstd::encode_all(
        &log(&[
            meta,
            timed("user_message", "ask", 1),
            timed("agent_message", "start", 2),
        ])[..],
        1,
    )
    .unwrap();
    put(
        &home,
        &format!(".codex/archived_sessions/{first}"),
        compressed,
    );
    let doc = check(&home, &["ask", "start", "progress", "done"]);
    assert_eq!(doc.session_id, ID);
    assert_eq!(doc.project, "/repo");
    assert_eq!(doc.updated, "2026-11-10T13:02:06Z");
    let cached = read(
        &home,
        Collector {
            skip: vec![ID.into()],
            ..Default::default()
        },
    );
    assert!(cached.docs.is_empty() && cached.visited.is_empty());
    assert_eq!(cached.groups, vec![(ID.to_owned(), vec![first, next])]);
}
#[test]
fn codex_segments_skip_subagent_and_preserve_distinct_timestamps() {
    let home = TempDir::new().unwrap();
    put(
        &home,
        &format!(".codex/sessions/rollout-2026-11-10T13-02-00-{ID}.jsonl"),
        log(&[timed("user_message", "continue", 1)]),
    );
    put(
        &home,
        &format!(".codex/sessions/rollout-2026-11-10T13-02-02-{ID}_{SEG}.jsonl"),
        log(&[
            timed("user_message", "continue", 3),
            timed("agent_message", "done", 4),
        ]),
    );
    put(
        &home,
        &format!(".codex/sessions/rollout-2026-11-10T13-02-03-{ID}_{ID}.jsonl"),
        log(&[
            json!({"type":"session_meta","payload":{"id":ID,"source":{"subagent":{}}}}),
            event("user_message", "PRIVATE"),
        ]),
    );
    let doc = check(&home, &["continue", "continue", "done"]);
    assert_eq!(doc.session_id, ID);
}
#[test]
fn codex_segments_no_partial_or_mixed_snapshot_on_error() {
    let home = TempDir::new().unwrap();
    put(
        &home,
        &format!(".codex/sessions/rollout-2026-11-10T13-02-00-{ID}.jsonl"),
        log(&[timed("user_message", "ask", 1)]),
    );
    let next = format!(".codex/archived_sessions/rollout-2026-11-10T13-02-02-{ID}_{SEG}.jsonl");
    for invalid in [
        b"{".to_vec(),
        log(&[
            json!({"type":"session_meta","payload":{"id":SEG}}),
            event("user_message", "PRIVATE"),
        ]),
    ] {
        put(&home, &next, invalid);
        let c = read(&home, Collector::default());
        assert!(c.docs.is_empty());
        assert_eq!(c.warnings.len(), 1);
    }
    put(&home, &next, log(&[timed("agent_message", "recovered", 2)]));
    check(&home, &["ask", "recovered"]);
}
#[test]
fn codex_metadata_ui_preference_and_skipped_output() {
    let home = TempDir::new().unwrap();
    put(
        &home,
        ".codex/sessions/2026/11/13/rollout-s.jsonl",
        log(&[
            json!({"type":"session_meta","payload":{"id":"session","cwd":"D:/photo","instructions":"PRIVATE"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":"PRIVATE"}}),
            event("user_message", "继续工作"),
            json!({"type":"response_item","payload":{"type":"function_call_output","output":"PRIVATE".repeat(70000)}}),
            event("agent_reasoning", "PRIVATE"),
            event("agent_message", "可以"),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":"可以"}}),
        ]),
    );
    let doc = check(&home, &["继续工作", "可以"]);
    assert_eq!(doc.session_id, "session");
    assert_eq!(doc.project, "D:/photo");
    assert!(!doc.updated.is_empty());
}
#[test]
fn long_rollout_and_split_last_record() {
    let home = TempDir::new().unwrap();
    let big = "a".repeat((128 << 10) * 2 + 64);
    let mut input = log(&[
        event("user_message", &big),
        event("agent_message", "complete"),
    ]);
    input.pop();
    put(&home, ".codex/sessions/rollout-large.jsonl", input);
    check(&home, &[&big, "complete"]);
}
#[test]
fn codex_skip_subagent_hidden_analysis_and_context() {
    let home = TempDir::new().unwrap();
    put(
        &home,
        ".codex/sessions/rollout-child.jsonl",
        log(&[
            json!({"type":"session_meta","payload":{"source":{"subagent":{}}}}),
            event("user_message", "PRIVATE"),
        ]),
    );
    put(
        &home,
        ".codex/archived_sessions/rollout-old.jsonl",
        log(&[
            json!({"type":"response_item","payload":{"role":"user","type":"message","content":"# AGENTS.md instructions PRIVATE"}}),
            json!({"type":"response_item","payload":{"role":"developer","type":"message","content":"PRIVATE"}}),
            json!({"type":"response_item","payload":{"role":"user","type":"message","content":[{"type":"input_text","text":"question"}]}}),
            json!({"type":"response_item","payload":{"role":"assistant","type":"message","channel":"analysis","content":"PRIVATE"}}),
            json!({"type":"response_item","timestamp":"2026-11-01T12:00:00Z","payload":{"role":"assistant","phase":"final_answer","type":"message","content":[{"type":"output_text","text":"answer"}]}}),
        ]),
    );
    assert!(
        check(&home, &["question", "answer"])
            .updated
            .starts_with("2026-11")
    );
}
#[test]
fn codex_zstd_multiframe_and_truncation() {
    let home = TempDir::new().unwrap();
    let mut data = zstd::encode_all(&log(&[event("user_message", "hello")])[..], 1).unwrap();
    data.extend(zstd::encode_all(&log(&[event("agent_message", "hi")])[..], 1).unwrap());
    put(
        &home,
        ".codex/archived_sessions/rollout-compressed.jsonl.zst",
        &data,
    );
    check(&home, &["hello", "hi"]);
    data.pop();
    put(
        &home,
        ".codex/archived_sessions/rollout-compressed.jsonl.zst",
        &data,
    );
    let out = read(&home, Collector::default());
    assert!(out.docs.is_empty());
    assert_eq!(out.warnings.len(), 1);
}
#[test]
fn local_allowlist_and_cache() {
    let home = TempDir::new().unwrap();
    let data = log(&[event("user_message", "PRIVATE")]);
    for path in [
        ".codex/credentials.json",
        ".codex/sessions/rollout-1.jsonl.bak",
        ".codex/sessions/not-a-rollout.jsonl",
        ".codex/sessions/rollout-skip.jsonl",
    ] {
        put(&home, path, &data);
    }
    let c = read(
        &home,
        Collector {
            skip: vec!["rollout-skip.jsonl".into()],
            ..Default::default()
        },
    );
    assert_eq!(c.visited, ["rollout-skip.jsonl"]);
    let mut c = Collector::default();
    scan(home.path(), &[], &mut c).unwrap();
    assert!(c.visited.is_empty());
}
#[test]
fn skip_bad_input_but_bubble_up_sink_error() {
    let home = TempDir::new().unwrap();
    put(&home, ".codex/sessions/rollout-PRIVATE.jsonl", b"{");
    put(
        &home,
        ".codex/sessions/rollout-ok.jsonl",
        log(&[event("user_message", "ok")]),
    );
    let c = read(&home, Collector::default());
    assert_eq!((c.docs.len(), c.warnings.len()), (1, 1));
    let mut c = Collector {
        fail: true,
        ..Default::default()
    };
    assert!(scan(home.path(), &["codex".into()], &mut c).is_err());
}
#[test]
fn claude_turns_only() {
    let home = TempDir::new().unwrap();
    put(
        &home,
        ".claude/projects/sample/id.jsonl",
        log(&[
            json!({"type":"user","sessionId":"stable","cwd":"/src","message":{"content":"fix"}}),
            json!({"type":"user","isMeta":true,"message":{"content":"PRIVATE"}}),
            json!({"type":"user","message":{"content":"<system-reminder>PRIVATE"}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","text":"PRIVATE"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"thinking","text":"PRIVATE"},{"type":"text","text":"ok"}]}}),
        ]),
    );
    put(
        &home,
        ".claude/projects/sample/id/subagents/s.jsonl",
        log(&[json!({"type":"user","message":{"content":"PRIVATE"}})]),
    );
    assert_eq!(check(&home, &["fix", "ok"]).session_id, "stable");
}
#[test]
fn gemini_snapshot() {
    let home = TempDir::new().unwrap();
    put(&home,".gemini/tmp/repo/chats/session-1.json",json!({"sessionId":"s","messages":[
        {"type":"user","content":[{"text":"ask"}]},
        {"type":"gemini","content":[{"thought":true,"text":"PRIVATE"},{"text":"ok"}],"toolCalls":[{"result":"PRIVATE"}]},
    ]}).to_string());
    assert_eq!(check(&home, &["ask", "ok"]).project, "repo");
}
#[test]
fn gemini_patch_remove_rewind() {
    let home = TempDir::new().unwrap();
    put(
        &home,
        ".gemini/tmp/repo/chats/session-1.jsonl",
        log(&[
            json!({"sessionId":"sid"}),
            json!({"id":"a","type":"user","content":"ask"}),
            json!({"id":"b","type":"gemini","content":"partial"}),
            json!({"$patch":{"id":"b","content":[{"text":"done"}]}}),
            json!({"id":"c","type":"user","content":"PRIVATE"}),
            json!({"$patch":{"removeIds":["c"]}}),
            json!({"id":"d","type":"user","content":"PRIVATE"}),
            json!({"$rewindTo":"b"}),
        ]),
    );
    check(&home, &["ask", "done"]);
}
#[test]
fn cursor_prefer_transcript() {
    let home = TempDir::new().unwrap();
    put(
        &home,
        ".cursor/projects/repo/agent-transcripts/x/x.jsonl",
        log(&[
            json!({"role":"user","message":{"content":[{"type":"text","text":"<user_info>PRIVATE</user_info><user_query>fix</user_query>"}]}}),
            json!({"role":"assistant","message":{"content":[{"type":"text","text":"done"},{"type":"tool_use","text":"PRIVATE"}]}}),
        ]),
    );
    put(
        &home,
        ".cursor/projects/repo/agent-transcripts/x.jsonl",
        log(&[json!({"role":"user","message":{"content":"PRIVATE"}})]),
    );
    put(&home, ".cursor/chats/other/x/store.db", b"must never open");
    assert_eq!(check(&home, &["fix", "done"]).project, "repo");
}
#[test]
fn cursor_editor_active_bubbles() {
    let home = TempDir::new().unwrap();
    let path = put(
        &home,
        "AppData/Roaming/Cursor/User/globalStorage/state.vscdb",
        b"",
    );
    let db = Connection::open(path).unwrap();
    db.execute_batch(r#"CREATE TABLE cursorDiskKV(key TEXT,value BLOB);
        INSERT INTO cursorDiskKV VALUES ('composerData:demo','{"workspaceIdentifier":{"uri":{"fsPath":"repo"}}}');
        INSERT INTO cursorDiskKV VALUES ('composerConvHeaders:demo:0','[{"bubbleId":"q"},{"bubbleId":"a"}]');
        INSERT INTO cursorDiskKV VALUES ('bubbleId:demo:q','{"type":1,"text":"ask"}');
        INSERT INTO cursorDiskKV VALUES ('bubbleId:demo:a','{"type":2,"text":"done","thinking":{"text":"PRIVATE"}}');
        INSERT INTO cursorDiskKV VALUES ('bubbleId:demo:extra','{"type":1,"text":"PRIVATE"}');
    "#).unwrap();
    drop(db);
    assert_eq!(check(&home, &["ask", "done"]).project, "repo");
}
#[test]
fn cursor_cli_unreferenced_blobs_not_read() {
    let home = TempDir::new().unwrap();
    let path = put(&home, ".cursor/chats/workspace/id/store.db", b"");
    let db = Connection::open(path).unwrap();
    db.execute_batch("CREATE TABLE meta(key,value); CREATE TABLE blobs(id,data);")
        .unwrap();
    db.execute(
        "INSERT INTO meta VALUES ('0',?1)",
        [hex::encode(
            br#"{"latestRootBlobId":"root","blobEncryptionKey":"PRIVATE"}"#,
        )],
    )
    .unwrap();
    let mut root = vec![];
    for (i, role, content) in [
        (0, "system", "PRIVATE"),
        (1, "user", "ask"),
        (2, "assistant", "ok"),
        (3, "user", "PRIVATE"),
    ] {
        if i < 3 {
            root.extend_from_slice(&[10, 32]);
            root.extend_from_slice(&[i; 32]);
        }
        db.execute(
            "INSERT INTO blobs VALUES (?1,?2)",
            [
                hex::encode([i; 32]),
                json!({"role":role,"content":content}).to_string(),
            ],
        )
        .unwrap();
    }
    db.execute("INSERT INTO blobs VALUES ('root',?1)", [root])
        .unwrap();
    drop(db);
    check(&home, &["ask", "ok"]);
}
#[test]
fn opencode_live_and_closed() {
    let home = TempDir::new().unwrap();
    let path = put(&home, ".local/share/opencode/opencode.db", b"");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        r#"PRAGMA journal_mode=WAL;
        CREATE TABLE session(id,directory,title,time_updated,parent_id);
        CREATE TABLE message(id,session_id,data,time_created);
        CREATE TABLE part(id,session_id,message_id,data);
        INSERT INTO session VALUES ('s','repo','title',1700000000000,NULL);
        INSERT INTO session VALUES ('child','repo','PRIVATE',0,'s');
        INSERT INTO message VALUES ('m1','s','{"role":"user"}',100);
        INSERT INTO message VALUES ('m2','s','{"role":"assistant"}',101);
        INSERT INTO part VALUES ('p1','s','m1','{"type":"text","text":"ask"}');
        INSERT INTO part VALUES ('p2','s','m2','{"type":"reasoning","text":"PRIVATE"}');
        INSERT INTO part VALUES ('p3','s','m2','{"type":"text","text":"ok"}');
    "#,
    )
    .unwrap();
    let before = fs::read(&path).unwrap();
    assert_eq!(check(&home, &["ask", "ok"]).project, "repo");
    assert_eq!(before, fs::read(&path).unwrap());
    drop(db);
    check(&home, &["ask", "ok"]);
}
#[test]
fn opencode_v2() {
    let home = TempDir::new().unwrap();
    let path = put(&home, ".local/share/opencode/opencode.db", b"");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        r#"CREATE TABLE session_v2(id,directory,title,time_updated,parent_id);
        CREATE TABLE session_message(id,session_id,data,type,seq,time_created);
        CREATE TABLE session_part(message_id,session_id,type,ordinal,data);
        INSERT INTO session_v2 VALUES ('s','repo','title',123,NULL);
        INSERT INTO session_message VALUES ('m1','s','{"text":"ask"}','user',1,100);
        INSERT INTO session_message VALUES ('m2','s','{}','assistant',2,101);
        INSERT INTO session_part VALUES ('m2','s','text',1,'{"text":"done"}');
        INSERT INTO session_part VALUES ('m2','s','tool',2,'{"text":"PRIVATE"}');
    "#,
    )
    .unwrap();
    drop(db);
    check(&home, &["ask", "done"]);
}
