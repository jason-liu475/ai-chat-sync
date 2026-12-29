use super::*;

use serde_json::json;
use tempfile::TempDir;
use zip::{ZipWriter, write::SimpleFileOptions};

#[derive(Default)]
struct TestSink {
    docs: Vec<Session>,
    warnings: usize,
    skipped: bool,
    seen: usize,
    reject: bool,
}

impl Sink for TestSink {
    fn unchanged(&mut self, _: &Path, _: &str) -> Result<bool> {
        self.seen += 1;
        Ok(self.skipped)
    }
    fn emit(&mut self, doc: Session) -> Result<()> {
        ensure!(!self.reject, "database error");
        self.docs.push(doc);
        Ok(())
    }
    fn warn(&mut self, _: &str) {
        self.warnings += 1;
    }
}
fn input<'a>() -> Input<'a> {
    Input {
        source: "manual",
        project: "",
    }
}
fn texts(s: &Session) -> Vec<&str> {
    s.messages.iter().map(|m| m.text.as_str()).collect()
}
fn write_zip(tmp: &TempDir, file: &str, entries: &[(&str, &str)]) {
    let path = tmp.path().join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut out = ZipWriter::new(File::create(path).unwrap());
    for (name, s) in entries {
        out.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
        )
        .unwrap();
        out.write_all(s.as_bytes()).unwrap();
    }
    out.finish().unwrap();
}

#[test]
fn chatgpt_branch_and_private_fields() {
    let tmp = tempfile::tempdir().unwrap();
    let data = json!([{"mapping":{
        "a":{"message":{"author":{"role":"user"},"create_time":1735689600,"content":{"content_type":"multimodal_text","parts":["问",{"content_type":"image_asset_pointer","text":"omit"}]}}},
        "b":{"parent":"a","message":{"role":"assistant","recipient":"python","content":"omit"}},
        "c":{"parent":"b","message":{"role":"assistant","channel":"analysis","content":"omit"}},
        "d":{"parent":"c","message":{"role":"assistant","metadata":{"is_visually_hidden_from_conversation":true},"content":"omit"}},
        "e":{"parent":"d","message":{"role":"assistant","content":{"content_type":"reasoning_recap","parts":["omit"]}}},
        "f":{"parent":"e","message":{"role":"assistant","content":{"content_type":"text","parts":["答"]},"channel":"final"}},
        "g":{"parent":"a","message":{"role":"assistant","content":"alternate"}}
        },"conversation_id":"selected","title":"标题","current_node":"f","update_time":1735689601}]);
    write_zip(
        &tmp,
        "chatgpt/课程/backup.zip",
        &[
            ("conversations-000.json", &data.to_string()),
            (
                "user.json",
                r#"{"messages":[{"role":"user","text":"omit"}]}"#,
            ),
            ("chat.html", "omit"),
        ],
    );
    let mut sink = TestSink::default();
    scan(tmp.path(), &mut sink).unwrap();
    assert_eq!((sink.warnings, sink.docs.len()), (0, 1));
    let doc = &sink.docs[0];
    assert_eq!(texts(doc), ["问", "答"]);
    assert_eq!(doc.source, "chatgpt");
    assert_eq!(doc.title, "标题");
    assert_eq!(doc.session_id, "selected");
    assert_eq!(doc.project, "课程");
    assert_eq!(doc.updated, "2025-01-01T00:00:01+00:00");
    assert_eq!(doc.messages[0].time, "2025-01-01T00:00:00+00:00");
}

#[test]
fn deepseek_both_formats() {
    let tmp = tempfile::tempdir().unwrap();
    let data = json!({"id":"42","current_message_id":2,"messages":[
        {"id":1,"role":"USER","parent_id":null,"fragments":[{"type":"REQUEST","content":"问"}]},
        {"id":2,"role":"ASSISTANT","parent_id":1,"fragments":[{"type":"THINK","content":"omit"},{"type":"FILE","content":"omit"},
            {"type":"TOOL_SEARCH","content":"omit"},{"type":"RESPONSE","content":"答"}]},
        {"id":3,"role":"ASSISTANT","parent_id":1,"fragments":[{"type":"RESPONSE","content":"omit"}]}]});
    let legacy = json!([{"inserted_at":"2025-01-01","mapping":{
        "x":{"message":{"fragments":[{"type":"REQUEST","content":"你好"}]}},
        "a":{"parent":"x","message":{"fragments":[{"type":"RESPONSE","content":"你好呀"}]}}
    }}]);
    write_zip(
        &tmp,
        "a.zip",
        &[
            ("chat_sessions/42.json", &data.to_string()),
            ("chat_sessions/42_files/private.md", "omit"),
        ],
    );
    fs::write(tmp.path().join("b.json"), legacy.to_string()).unwrap();
    let mut sink = TestSink::default();
    scan(tmp.path(), &mut sink).unwrap();
    assert_eq!((sink.warnings, sink.docs.len()), (0, 2));
    assert!(sink.docs.iter().all(|d| d.source == "deepseek"));
    assert_eq!(texts(&sink.docs[0]), ["问", "答"]);
    assert_eq!(texts(&sink.docs[1]), ["你好", "你好呀"]);
}

#[test]
fn claude_tool_blocks_and_loose_transcript() {
    let mut sink = TestSink::default();
    let data = json!({"conversations":[{"uuid":"abc","name":"标题","chat_messages":[
        {"sender":"human","text":"问"},{"sender":"assistant","text":"omit","content":[
        {"type":"thinking","text":"omit"},{"type":"tool_use","text":"omit"},{"type":"text","text":"答"}]}]}]});
    json::parse(&mut data.to_string().as_bytes(), input(), &mut sink).unwrap();
    assert_eq!(sink.docs[0].source, "claude");
    assert_eq!(sink.docs[0].session_id, "abc");
    assert_eq!(texts(&sink.docs[0]), ["问", "答"]);
    let loose = json!([{"role":"developer","content":"omit"},{"role":"tool","content":"omit"},
        {"role":"user","text":"问"},{"role":"assistant","text":"答"}]);
    json::parse(&mut loose.to_string().as_bytes(), input(), &mut sink).unwrap();
    assert_eq!(texts(&sink.docs[1]), ["问", "答"]);
}

#[test]
fn takeout_activity_ignores_script_and_other_exports() {
    let tmp = tempfile::tempdir().unwrap();
    write_zip(
        &tmp,
        "g.zip",
        &[
            (
                "Takeout/My Activity/Gemini Apps/MyActivity.html",
                concat!(
                    "<div class='content-cell mdl'>Prompted&nbsp;问题<br>Jan 1, 2025, 2:03:04 PM UTC<br><p>答案</p>",
                    "<script>omit</script><style>omit</style></div><div class='content-cell'>Other</div>"
                ),
            ),
            (
                "Takeout/My Activity/Gemini Apps/MyActivity.json",
                r#"[{"title":"Prompted second","description":"<p>中文 &amp; &#65;</p>","time":"2025-01-02T00:00:00Z"},{"title":"Click"}]"#,
            ),
            (
                "Takeout/My Activity/Search/MyActivity.json",
                r#"[{"title":"Prompted other"}]"#,
            ),
        ],
    );
    let mut sink = TestSink::default();
    scan(tmp.path(), &mut sink).unwrap();
    assert_eq!((sink.warnings, sink.docs.len()), (0, 2));
    assert_eq!(texts(&sink.docs[0]), ["问题", "答案"]);
    assert_eq!(sink.docs[0].updated, "2025-01-01T14:03:04+00:00");
    assert_eq!(texts(&sink.docs[1]), ["second", "中文 & A"]);
    assert!(sink.docs.iter().all(|d| d.source == "gemini"));
    text::takeout(&mut b"<script>unterminated".as_slice(), input(), &mut sink).unwrap();
}

#[test]
fn markdown_fences_and_python_compatible_id() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("doubao/house")).unwrap();
    fs::write(
        tmp.path().join("doubao/house/chat.txt"),
        "\u{feff}我：问🐱\r\n豆包：<think>omit</think>答",
    )
    .unwrap();
    fs::write(tmp.path().join("cursor.md"),"# Title\n_Exported_\n---\n**User**\nhello\n---\n**Cursor**\nhi\n~~~\nUser: keep\n~~~\n---\n**Tool**\nomit").unwrap();
    let mut sink = TestSink::default();
    scan(tmp.path(), &mut sink).unwrap();
    assert_eq!((sink.warnings, sink.docs.len()), (0, 2));
    assert_eq!(texts(&sink.docs[0]), ["hello", "hi\n~~~\nUser: keep\n~~~"]);
    assert_eq!(sink.docs[0].source, "cursor");
    assert_eq!(texts(&sink.docs[1]), ["问🐱", "答"]);
    assert_eq!(sink.docs[1].project, "house");
    assert_eq!(
        sink.docs[1].session_id,
        "import-cc7f1155d48294cf5ee50ab06c2add81e18e738e12f56ee9213ca3a2f81acfa2"
    );
}

#[test]
fn ignore_unselected_paths_and_skip_unchanged() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir_all(tmp.path().join("a/b/c")).unwrap();
    for file in [
        "a/b/c/note.txt",
        "a/.secret.txt",
        "a/b/file.csv",
        "~chat.txt",
    ] {
        fs::write(tmp.path().join(file), "ignore").unwrap();
    }
    fs::write(tmp.path().join("note.txt"), "自选文本").unwrap();
    let mut sink = TestSink::default();
    scan(tmp.path(), &mut sink).unwrap();
    assert_eq!((sink.seen, sink.docs.len()), (1, 1));
    assert_eq!(texts(&sink.docs[0]), ["自选文本"]);
    sink.skipped = true;
    scan(tmp.path(), &mut sink).unwrap();
    assert_eq!((sink.seen, sink.docs.len()), (2, 1));
}

#[test]
fn malformed_input_is_isolated_and_no_zip_extraction() {
    let tmp = tempfile::tempdir().unwrap();
    let msg = r#"{"messages":[{"role":"user","text":"ok"}]}"#;
    write_zip(
        &tmp,
        "x.zip",
        &[
            ("../conversations.json", msg),
            ("/conversations.json", msg),
            ("conversations-001.json", "oops"),
            ("conversations-002.json", msg),
        ],
    );
    fs::write(tmp.path().join("a.zip"), "bad").unwrap();
    fs::write(tmp.path().join("b.json"), "{").unwrap();
    fs::write(
        tmp.path().join("c.json"),
        r#"{"mapping":{"a":{"parent":"a","message":{"role":"user","text":"ignore"}}}}"#,
    )
    .unwrap();
    let mut sink = TestSink::default();
    scan(tmp.path(), &mut sink).unwrap();
    assert_eq!(sink.docs.len(), 1);
    assert!(sink.warnings >= 4);
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 4);
}

#[test]
fn quoted_braces_and_multibyte_boundaries() {
    let sample = json!({"messages":[{"role":"user","text":"「{{中\\\"}}」"}]});
    let data = serde_json::to_vec(&vec![sample; 20]).unwrap();
    for chunk in [1, 2, 3, 4, 17, 63, 256, 2048] {
        let mut sink = TestSink::default();
        let mut reader = BufReader::with_capacity(chunk, data.as_slice());
        json::parse(&mut reader, input(), &mut sink).unwrap();
        assert_eq!(sink.docs.len(), 20);
        assert_eq!(texts(&sink.docs[0]), ["「{{中\\\"}}」"]);
    }
    for bad in ["[{},]", "[{}{}]", "{}!", "[\"x\"]", "{", "[", "[]\n1"] {
        assert!(json::parse(&mut bad.as_bytes(), input(), &mut TestSink::default()).is_err());
    }
}

#[test]
fn database_failure_must_abort_scan() {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("note.txt"), "不能忽略写入错误").unwrap();
    let mut sink = TestSink {
        reject: true,
        ..Default::default()
    };
    assert!(
        scan(tmp.path(), &mut sink)
            .unwrap_err()
            .is::<OutputFailed>()
    );
    assert_eq!(sink.warnings, 0);
}
