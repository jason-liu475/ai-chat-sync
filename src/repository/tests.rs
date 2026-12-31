use super::*;
use std::cell::Cell;

const URL: &str = "https://gitee.com/user/ai-chat-history.git";
#[derive(Default)]
struct Mock {
    posts: Cell<usize>,
    refuse: bool,
    archive: &'static str,
    has_recovery: bool,
}
impl Provider for Mock {
    fn account(&self, _: &str) -> Result<String> {
        Ok("user".into())
    }
    fn create(&self, p: &str, n: &str, a: &str) -> Result<String> {
        assert_eq!((p, n, a), ("gitee", "ai-chat-history", "user"));
        self.posts.set(self.posts.get() + 1);
        self.verify(URL)?;
        Ok(URL.into())
    }
    fn verify(&self, _: &str) -> Result<()> {
        ensure!(!self.refuse, "not private");
        Ok(())
    }
    fn inspect(&self, _: &Path, _: &str) -> Result<Value> {
        let archive = if self.archive.is_empty() {
            "empty"
        } else {
            self.archive
        };
        Ok(json!({"archive":archive,"recovery_enabled":self.has_recovery}))
    }
    fn check_contents(&self, _: &Path, _: &str) -> Result<()> {
        ensure!(!self.refuse, "wrong key");
        Ok(())
    }
}
fn create(confirm: bool) -> Command {
    Command::Create {
        provider: "gitee".into(),
        name: "ai-chat-history".into(),
        account: "user".into(),
        confirm,
    }
}
fn enable(confirm: bool) -> Command {
    Command::Enable {
        remote: URL.into(),
        confirm,
        sync: false,
    }
}
fn init(root: &Path) -> Result<()> {
    let cfg = Config::new(String::new(), vec!["secret-project".into()], vec![], 300)?;
    cfg.init(root, None)?;
    index::connect(root)?;
    Ok(())
}

#[test]
fn language_requests_accept_only_the_mode_field() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("archive");
    for input in [
        json!({}),
        json!({"mode":"fr"}),
        json!({"mode":1}),
        json!({"mode":"en","password":"discard-me"}),
        json!({"mode":"zh","action":"init"}),
    ] {
        assert!(request(&root, "language", input).is_err());
    }
    assert_eq!(temp.path().read_dir()?.count(), 0);
    Ok(())
}

#[test]
fn restore_requires_explicit_confirmation_and_merge_choice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    // Use a nonempty destination so even a regression can't reach the network.
    fs::write(dir.path().join("keep.txt"), b"test")?;
    for (confirm, merge, expected) in [
        (
            false,
            json!(true),
            crate::i18n::tr("请确认密码恢复操作", "Confirm the password"),
        ),
        (
            true,
            Value::Null,
            crate::i18n::tr("请确认是否合并", "Choose whether to merge"),
        ),
        (
            true,
            json!("true"),
            crate::i18n::tr("请确认是否合并", "Choose whether to merge"),
        ),
    ] {
        let mut input = json!({"remote":URL,"password":"sample recovery phrase","confirm":confirm});
        if !merge.is_null() {
            input["merge"] = merge;
        }
        let error = request(dir.path(), "restore", input).unwrap_err();
        assert!(error.to_string().contains(expected), "{error}");
    }
    Ok(())
}

#[test]
fn creation_is_explicit_and_staged_until_enabled() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("db");
    let mock = Mock::default();
    assert_eq!(status(&root)?["state"], "uninitialized");
    init(&root)?;
    let path = root.join("config.json");
    let mut orig: Value = serde_json::from_slice(&fs::read(&path)?)?;
    orig["future_setting"] = json!(9);
    fs::write(&path, serde_json::to_vec(&orig)?)?;
    assert!(execute(&root, create(false), &mock).is_err());
    assert_eq!(mock.posts.get(), 0);
    let result = execute(&root, create(true), &mock)?;
    assert_eq!(result["state"], "staged");
    assert_eq!(result["download_only"], false);
    assert_eq!(
        result["repository"]["web_url"],
        "https://gitee.com/user/ai-chat-history"
    );
    assert!(!result.to_string().contains("secret-project"));
    let mut page = request(&root, "status", json!({}))?;
    let language = page.as_object_mut().unwrap().remove("language").unwrap();
    assert_eq!(language["mode"], "auto");
    assert_eq!(language["effective"], language["system"]);
    assert_eq!(page, result);
    assert!(execute(&root, create(true), &mock).is_err());
    assert_eq!(mock.posts.get(), 1);
    assert!(Config::load(&root)?.remote.is_empty());
    let scan = crate::archive::sync(&root, temp.path(), false, true)?;
    assert_eq!(scan["sessions"], 0);
    assert!(scan.get("sent").is_none() && !root.join("mirror.git").exists());
    assert!(execute(&root, enable(false), &mock).is_err());
    assert!(
        execute(
            &root,
            Command::Enable {
                remote: "https://gitee.com/user/other".into(),
                confirm: true,
                sync: false,
            },
            &mock
        )
        .is_err()
    );
    assert!(
        execute(
            &root,
            enable(true),
            &Mock {
                refuse: true,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert_eq!(status(&root)?["state"], "staged");
    let active = execute(&root, enable(true), &mock)?;
    assert_eq!(active["state"], "configured");
    assert_eq!(active["repository"]["remote"], URL);
    assert!(execute(&root, Command::Discard { remote: URL.into() }, &mock).is_err());
    assert!(execute(&root, create(true), &mock).is_err());
    assert_eq!(mock.posts.get(), 1);
    let saved: Value = serde_json::from_slice(&fs::read(path)?)?;
    assert_eq!(saved["remote"], URL);
    assert_eq!(saved["future_setting"], 9);
    assert_eq!(saved["device"], orig["device"]);
    assert!(saved.get("pending_remote").is_none());
    Ok(())
}

#[test]
fn download_only_restore_blocks_automatic_import_until_enabled() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("archive");
    // Match a previous version's restored archive without any new config fields.
    let mut cfg = Config::new(String::new(), vec!["*".into()], vec![], 300)?;
    cfg.pending_remote = URL.into();
    cfg.init(&root, None)?;
    index::connect(&root)?;
    fs::create_dir(root.join("mirror.git"))?;
    fs::write(root.join("mirror.git/aichat-remote"), URL)?;
    let inbox = root.join("inbox/manual/demo");
    fs::create_dir_all(&inbox)?;
    fs::write(inbox.join("chat.txt"), "sample message")?;
    let mock = Mock::default();
    let timer = || crate::archive::sync(&root, dir.path(), false, true);
    assert_eq!(status(&root)?["download_only"], true);
    assert_eq!(timer()?["download_only"], true);
    assert_eq!(status(&root)?["sessions"], 0);
    assert!(status(&root)?["last_scan"].is_null());
    let local = execute(&root, Command::Discard { remote: URL.into() }, &mock)?;
    assert_eq!(local["state"], "local");
    assert_eq!(local["download_only"], true);
    assert_eq!(local["bound_remote"], URL);
    assert_eq!(timer()?["download_only"], true);
    assert!(execute(&root, create(true), &mock).is_err());
    assert_eq!(mock.posts.get(), 0);
    let connect = |url: &str| execute(&root, Command::Connect { remote: url.into() }, &mock);
    assert!(connect("https://gitee.com/user/other.git").is_err());
    assert_eq!(connect(URL)?["download_only"], true);
    let manual = crate::archive::sync(&root, dir.path(), true, false)?;
    assert_eq!(manual["sessions"], 1);
    assert!(manual.get("sent").is_none());
    let scheduled = timer()?;
    assert_eq!(scheduled["download_only"], true, "{scheduled}");
    assert!(scheduled.get("sent").is_none());
    assert!(status(&root)?["last_remote"].is_null());
    assert!(execute(&root, enable(false), &mock).is_err());
    let active = execute(&root, enable(true), &mock)?;
    assert_eq!(active["download_only"], false);
    assert_eq!(active["state"], "configured");
    Ok(())
}

#[test]
fn ordinary_local_archive_allows_scheduled_import() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("archive");
    init(&root)?;
    let inbox = root.join("inbox/manual/secret-project");
    fs::create_dir_all(&inbox)?;
    fs::write(inbox.join("chat.txt"), "local test")?;
    assert_eq!(status(&root)?["download_only"], false);
    let scan = crate::archive::sync(&root, dir.path(), false, true)?;
    assert_eq!(scan["sessions"], 1);
    assert!(scan.get("sent").is_none());
    Ok(())
}

#[test]
fn connect_verify_discard_and_strict_request_validation() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    init(root)?;
    let old = fs::read(root.join("config.json"))?;
    let url = "git@gitlab.com:group/sub/chats.git";
    let connect = || Command::Connect { remote: url.into() };
    let mock = Mock::default();
    assert!(
        execute(
            root,
            connect(),
            &Mock {
                refuse: true,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert!(request(root, "enable", json!({"remote":url})).is_err());
    assert!(request(root, "create", json!({"action":"show"})).is_err());
    assert!(request(root, "connect", json!({"remote":url,"token":"forbidden"})).is_err());
    assert!(
        request(
            root,
            "connect",
            json!({"remote":"https://x:password@github.com/test/a.git"})
        )
        .is_err()
    );
    assert_eq!(fs::read(root.join("config.json"))?, old);
    let saved = execute(root, connect(), &mock)?;
    assert_eq!(
        saved["repository"]["web_url"],
        "https://gitlab.com/group/sub/chats"
    );
    assert_eq!(saved["repository"]["remote"], url);
    assert_eq!(
        request(root, "discard", json!({"remote":url}))?["state"],
        "local"
    );
    assert_eq!(mock.posts.get(), 0);
    Ok(())
}

#[test]
fn connect_reports_mismatched_archive_and_sync_request_is_strict() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    init(root)?;
    assert!(request(root, "sync", json!({"extra":true})).is_err());
    assert!(request(root, "sync", json!({})).is_err());
    let mismatch = Mock {
        archive: "mismatch",
        has_recovery: true,
        ..Default::default()
    };
    let connected = execute(root, Command::Connect { remote: URL.into() }, &mismatch)?;
    assert_eq!(connected["state"], "staged");
    assert_eq!(connected["recovery_enabled"], true);
    assert_eq!(
        connected["remote_check"],
        json!({"archive":"mismatch","recovery_enabled":true})
    );
    assert!(Config::load(root)?.remote.is_empty());
    Ok(())
}

#[test]
fn busy_worker_prevents_duplicate_posts_and_unexpected_init() -> Result<()> {
    let t = tempfile::tempdir()?;
    let root = t.path().join("data");
    assert!(request(&root, "init", json!({})).is_err());
    assert!(!root.exists());
    assert_eq!(
        request(&root, "init", json!({"all_projects":true}))?["state"],
        "local"
    );
    assert!(request(&root, "init", json!({"all_projects":true})).is_err());
    let lock = fs::File::create(root.join("worker.lock"))?;
    lock.try_lock()?;
    let mock = Mock::default();
    assert!(execute(&root, create(true), &mock).is_err());
    assert_eq!(mock.posts.get(), 0);
    Ok(())
}
