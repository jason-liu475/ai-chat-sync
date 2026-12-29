use super::*;

struct Fixture {
    _temp: tempfile::TempDir,
    remote: PathBuf,
    a: GitStore,
    b: GitStore,
}

impl Fixture {
    fn new() -> Result<Self> {
        let temp = tempfile::tempdir()?;
        let remote = temp.path().join("sample remote.git");
        let status = base_cmd(temp.path())
            .args([
                "init",
                "--bare",
                "--template=",
                "--quiet",
                "--initial-branch=main",
                "--object-format=sha1",
            ])
            .arg(&remote)
            .status()?;
        ensure!(status.success());
        let a = GitStore::local(&temp.path().join("a"), &remote)?;
        let b = GitStore::local(&temp.path().join("b"), &remote)?;
        Ok(Self {
            _temp: temp,
            remote,
            a,
            b,
        })
    }

    fn seed(&self, path: &str, mode: &str) -> Result<()> {
        let mut cmd = base_cmd(&self.remote);
        cmd.args(["fast-import", "--quiet", "--done"]);
        stream(cmd, |stdin, _| {
            writeln!(
                stdin,
                "commit refs/heads/main\ncommitter Test <test@localhost> 1000000000 +0000\ndata 4\nseed\nM {mode} inline {path}\ndata 4\ntest\n\ndone"
            )?;
            Ok(())
        })
    }
}

fn record(device: &str) -> String {
    format!("data/{}/{}.bin", device.repeat(32), "1".repeat(64))
}
fn change(path: &str, data: &[u8]) -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([(path.to_owned(), data.to_vec())])
}

#[test]
fn strict_remote_validation() {
    for host in ["github.com", "gitlab.com", "gitee.com"] {
        for prefix in [format!("https://{host}/"), format!("git@{host}:")] {
            let repo = format!("{prefix}org/chat-sync");
            for suffix in ["", ".git", "/", ".git/"] {
                assert_eq!(
                    validate_remote(&format!("{repo}{suffix}")).unwrap(),
                    format!("{repo}.git")
                );
            }
        }
    }
    for url in [
        "git@other.net:user/repo.git",
        "http://github.com/user/repo",
        "https://gitee.com/me/repo?access_token=oops",
        "https://user@gitee.com/me/repo",
        "https://github.com/user/../repo",
        "git@gitee.com:owner/%2frepo",
        "https://gitee.com:user/repo",
        "git@github.com/org/secret.git",
        "C:/repo",
        "https://github.com.example.com/user/repo",
        "https://gitee.com/u/r\n",
        "https://gitlab.com//team/repo",
    ] {
        assert!(validate_remote(url).is_err());
    }
}

#[test]
fn credentials_are_per_provider_and_not_arguments() -> Result<()> {
    let store = GitStore::new(Path::new("."), "https://gitee.com/a/b")?;
    let mut cmd = store.git(&["ls-remote", &store.remote]);
    Basic::new("gitee.com", "test", "secret").apply(&mut cmd);
    assert!(
        !cmd.get_args()
            .any(|v| v.to_string_lossy().contains("secret"))
    );
    let params: BTreeMap<_, _> = cmd
        .get_envs()
        .flat_map(|(k, v)| v.map(|v| (k.to_string_lossy(), v.to_string_lossy())))
        .collect();
    assert_eq!(
        params["GIT_CONFIG_KEY_0"],
        "http.https://gitee.com/.extraHeader"
    );
    assert_eq!(
        params["GIT_CONFIG_VALUE_0"],
        "Authorization: Basic dGVzdDpzZWNyZXQ="
    );
    for key in [
        "GIT_DIR",
        "GIT_CURL_VERBOSE",
        "GITEE_TOKEN",
        "GITHUB_TOKEN",
        "GITLAB_TOKEN",
    ] {
        assert!(!params.contains_key(key));
    }
    Ok(())
}

#[test]
fn two_devices_retry_and_incremental_stream() -> Result<()> {
    let Fixture {
        mut a,
        mut b,
        _temp,
        ..
    } = Fixture::new()?;
    a.pull()?;
    assert!(a.snapshot().is_empty());
    assert!(a.publish(&change(VAULT, b"vault"))?);
    b.pull()?;
    let known = b.snapshot().clone();
    assert_eq!(b.read(VAULT)?, b"vault");
    b.files(&known, &mut |_, _| panic!("no changed files"))?;
    let data = b"opaque\0\ndone\nM 100644 inline other\n";
    assert!(a.publish(&change(&record("a"), data))?);
    assert!(b.publish(&change(&record("b"), b"blob"))?);
    let mut result = BTreeMap::new();
    b.files(&known, &mut |name, data| {
        result.insert(name.to_owned(), data.to_vec());
        Ok(())
    })?;
    assert_eq!(
        result,
        BTreeMap::from([
            (record("a"), data.to_vec()),
            (record("b"), b"blob".to_vec())
        ])
    );
    a.pull()?;
    assert_eq!(a.snapshot(), b.snapshot());
    assert!(!a.publish(&change(&record("a"), data))?);
    assert!(a.publish(&change(&record("a"), b"new"))?);
    assert!(b.publish(&change(&record("a"), b"conflict")).is_err());
    b.pull()?;
    assert_eq!(b.read(&record("a"))?, b"new");
    assert_eq!(
        a.small(&["-C", &a.remote, "rev-list", "--count", "HEAD"])?,
        "4"
    );
    Ok(())
}

#[test]
fn concurrent_initialization_never_replaces_vault() -> Result<()> {
    let mut f = Fixture::new()?;
    f.a.pull()?;
    f.b.pull()?;
    f.a.publish(&change(VAULT, b"first"))?;
    assert!(f.b.publish(&change(VAULT, b"other")).is_err());
    assert_eq!(f.b.read(VAULT)?, b"first");
    assert!(f.a.publish(&change(VAULT, b"other")).is_err());
    Ok(())
}

#[test]
fn readme_and_bare_repository_isolation() -> Result<()> {
    let mut f = Fixture::new()?;
    f.seed("README.md", "100644")?;
    f.a.pull()?;
    fs::write(f.a.root.join("untracked"), b"never publish")?;
    f.a.publish(&change(VAULT, b"opaque"))?;
    assert_eq!(
        f.a.small(&["-C", &f.a.remote, "ls-tree", "--name-only", "HEAD"])?
            .lines()
            .collect::<Vec<_>>(),
        ["README.md", "vault.bin"]
    );
    fs::write(f.a.root.join("config"), "[include]\npath=unexpected\n")?;
    assert!(f.a.pull().is_err());
    Ok(())
}

#[test]
fn no_arbitrary_upload_paths_or_unsafe_remote_content() -> Result<()> {
    let mut f = Fixture::new()?;
    for name in [
        "../vault.bin",
        "README.md",
        "vault.bin\n",
        "config",
        "data/plain.bin",
        &record("A"),
    ] {
        assert!(f.a.publish(&change(name, b"data")).is_err());
    }
    assert!(!f.a.root.exists());
    for (path, mode) in [
        ("src/main.rs", "100644"),
        ("vault.bin", "120000"),
        (&record("a"), "100644"),
    ] {
        let mut f = Fixture::new()?;
        f.seed(path, mode)?;
        assert!(f.a.pull().is_err());
    }
    Ok(())
}

#[test]
fn large_blob_roundtrip_and_failed_callback() -> Result<()> {
    let mut f = Fixture::new()?;
    f.a.pull()?;
    let mut changes = change(VAULT, b"opaque");
    changes.insert(record("a"), vec![0x12; 2 * 1024 * 1024]);
    f.a.publish(&changes)?;
    f.b.pull()?;
    assert!(
        f.b.files(&Snapshot::new(), &mut |_, _| bail!("callback stopped"))
            .is_err()
    );
    let mut count = 0;
    f.b.files(&Snapshot::new(), &mut |name, bytes| {
        assert_eq!(bytes, &changes[name]);
        count += 1;
        Ok(())
    })?;
    assert_eq!(count, 2);
    Ok(())
}
