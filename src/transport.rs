//! Private, dedicated Git object store. No checkout, worktree, staging or hooks.
mod auth;
mod provider;
#[cfg(windows)]
mod proxy;
mod recovery;

pub use provider::{account, create_private, describe_remote, verify_private};

use anyhow::{Context, Result, anyhow, bail, ensure};
use auth::{Basic, Endpoint};
use sha1::{Digest, Sha1};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::mpsc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Snapshot = BTreeMap<String, String>;
type Visitor<'a> = dyn FnMut(&str, &[u8]) -> Result<()> + 'a;
const MAX_BLOB: usize = 64 * 1024 * 1024;
const VAULT: &str = "vault.bin";
const UPSTREAM: &str = "refs/aichat/upstream";
const DEVNULL: &str = if cfg!(windows) { "NUL" } else { "/dev/null" };

pub fn validate_remote(remote: &str) -> Result<String> {
    let e = Endpoint::parse(remote)?;
    let (prefix, sep) = if e.ssh {
        ("git@", ":")
    } else {
        ("https://", "/")
    };
    Ok(format!("{prefix}{}{sep}{}.git", e.host, e.slug))
}

fn is_hex(s: &str, width: usize) -> bool {
    s.len() == width
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn data_path(path: &str) -> bool {
    path == VAULT
        || path
            .strip_prefix("data/")
            .and_then(|s| s.strip_suffix(".bin"))
            .and_then(|s| s.split_once('/'))
            .is_some_and(|(device, id)| is_hex(device, 32) && is_hex(id, 64))
}

fn linked(path: &Path) -> Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Ok(true);
        }
    }
    Ok(meta.is_symlink())
}

fn base_cmd(root: &Path) -> Command {
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd.current_dir(root)
        .stderr(Stdio::null())
        .stdin(Stdio::null())
        .stdout(Stdio::piped());
    for (key, _) in env::vars_os() {
        let upper = key.to_string_lossy().to_ascii_uppercase();
        if [
            "GIT_", "GITEE_", "GITHUB_", "GITLAB_", "GH_", "GLAB_", "GCM_",
        ]
        .iter()
        .any(|prefix| upper.starts_with(prefix))
        {
            cmd.env_remove(key);
        }
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "Never")
        .env("GIT_NO_REPLACE_OBJECTS", "1").env("LC_ALL", "C")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -o ForwardAgent=no -o ConnectTimeout=20 -o ServerAliveInterval=15 -o ServerAliveCountMax=3");
    cmd
}

// Never log captured output or arguments; credential helpers can return tokens.
fn run_timed(mut cmd: Command, input: &[u8], seconds: u64, max: usize) -> Result<Vec<u8>> {
    if !input.is_empty() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd
        .spawn()
        .context(crate::i18n::tr("无法启动 Git。", "Could not start Git."))?;
    let mut stdin = child.stdin.take();
    let out = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    let input = input.to_owned();
    std::thread::spawn(move || {
        let run = || -> std::io::Result<Vec<u8>> {
            if let Some(mut w) = stdin.take() {
                w.write_all(&input)?;
            }
            let mut data = Vec::new();
            out.take(max as u64 + 1).read_to_end(&mut data)?;
            Ok(data)
        };
        let _ = tx.send(run());
    });
    let data = match rx.recv_timeout(Duration::from_secs(seconds)) {
        Ok(Ok(b)) if b.len() <= max => b,
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            bail!(crate::i18n::tr(
                "Git 操作超时或响应过大。",
                "Git timed out or returned too much data."
            ))
        }
    };
    ensure!(
        child.wait()?.success(),
        crate::i18n::tr(
            "Git 操作失败，请检查网络、仓库权限及分支保护。",
            "Git operation failed. Check your network, repository permissions and branch protection."
        )
    );
    Ok(data)
}

fn stream<T>(
    mut cmd: Command,
    f: impl FnOnce(&mut ChildStdin, &mut BufReader<ChildStdout>) -> Result<T>,
) -> Result<T> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .spawn()
        .context(crate::i18n::tr("无法启动 Git。", "Could not start Git."))?;
    let result = f(
        &mut child.stdin.take().unwrap(),
        &mut BufReader::new(child.stdout.take().unwrap()),
    );
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let value = result?;
    ensure!(
        status.success(),
        crate::i18n::tr(
            "Git 对象流操作失败。",
            "Failed to process the Git object stream."
        )
    );
    Ok(value)
}

pub struct GitStore {
    root: PathBuf,
    remote: String,
    local: bool,
    head: Option<String>,
    branch: String,
    entries: Snapshot,
}

impl GitStore {
    pub fn new(root: &Path, remote: &str) -> Result<Self> {
        Ok(Self::from_parts(root, validate_remote(remote)?, false))
    }

    #[cfg(test)]
    pub fn local(root: &Path, remote: &Path) -> Result<Self> {
        ensure!(
            remote.is_absolute()
                && remote.join("HEAD").is_file()
                && remote.join("objects").is_dir(),
            crate::i18n::tr(
                "需要本地测试裸仓库。",
                "A local bare repository is required for this test."
            )
        );
        Ok(Self::from_parts(
            root,
            remote
                .to_str()
                .context(crate::i18n::tr("无效路径", "Invalid path."))?
                .to_owned(),
            true,
        ))
    }

    fn from_parts(root: &Path, remote: String, local: bool) -> Self {
        Self {
            root: root.to_path_buf(),
            remote,
            local,
            head: None,
            branch: String::new(),
            entries: Snapshot::new(),
        }
    }

    fn git(&self, args: &[&str]) -> Command {
        let mut cmd = base_cmd(&self.root);
        cmd.env("GIT_CONFIG_GLOBAL", DEVNULL)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_ALLOW_PROTOCOL",
                if self.local {
                    "file"
                } else if self.remote.starts_with("git@") {
                    "ssh"
                } else {
                    "https"
                },
            );
        // Ciphertext has no useful deltas. Constrain Git's own peak memory.
        for setting in [
            &format!("core.hooksPath={DEVNULL}"),
            "http.followRedirects=false",
            "http.lowSpeedLimit=1",
            "http.lowSpeedTime=60",
            "gc.auto=0",
            "maintenance.auto=false",
            "fetch.fsckObjects=true",
            "pack.threads=1",
            "pack.window=0",
            "core.compression=0",
            "core.bigFileThreshold=1m",
        ] {
            cmd.arg("-c").arg(setting);
        }
        cmd.args(args);
        cmd
    }

    fn small(&self, args: &[&str]) -> Result<String> {
        let out = self
            .git(args)
            .output()
            .context(crate::i18n::tr("不能启动 Git。", "Could not start Git."))?;
        ensure!(
            out.status.success(),
            if crate::i18n::is_zh() {
                format!("git {} 失败，请检查本地缓存。", args[0])
            } else {
                format!("git {} failed. Check the local cache.", args[0])
            }
        );
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    }

    fn network(&self, args: &[&str], auth: Option<&Basic>) -> Result<Vec<u8>> {
        let mut cmd = self.git(args);
        if let Some(auth) = auth {
            #[cfg(windows)]
            if let Some(proxy) = proxy::system(Endpoint::parse(&self.remote)?.host) {
                cmd.env("HTTPS_PROXY", proxy);
            }
            auth.apply(&mut cmd);
        }
        run_timed(cmd, &[], 180, 2 * 1024 * 1024)
    }

    fn init(&self) -> Result<()> {
        ensure!(
            !linked(&self.root)?,
            crate::i18n::tr(
                "Git 缓存目录不能是链接。",
                "The Git cache directory cannot be a link."
            )
        );
        fs::create_dir_all(&self.root)?;
        let marker = self.root.join("aichat-remote");
        if self.root.read_dir()?.next().is_none() {
            self.small(&[
                "init",
                "--bare",
                "--quiet",
                "--template=",
                "--initial-branch=cache",
                "--object-format=sha1",
            ])?;
            fs::File::create_new(&marker)?.write_all(self.remote.as_bytes())?;
        }
        for part in [
            "aichat-remote",
            "config",
            "objects",
            "refs",
            "HEAD",
            "objects/info",
            "objects/pack",
        ] {
            ensure!(
                !linked(&self.root.join(part))?,
                crate::i18n::tr(
                    "Git 缓存存在异常链接。",
                    "Unexpected link in the Git cache."
                )
            );
        }
        ensure!(
            marker.is_file()
                && fs::read_to_string(marker)? == self.remote
                && self.root.join("HEAD").is_file()
                && self.root.join("objects").is_dir()
                && !self.root.join("objects/info/alternates").exists(),
            crate::i18n::tr(
                "缓存已绑定其他远端或目录异常，请使用专用目录。",
                "This cache belongs to a different remote or the directory is invalid. Use a dedicated directory."
            )
        );
        // No remote URL rewrites or config includes in this dedicated bare cache.
        let config = fs::read_to_string(self.root.join("config"))?;
        let mut bare = false;
        for line in config.lines().map(str::trim) {
            if line.is_empty() || line == "[core]" {
                continue;
            }
            let (k, v) = line.split_once('=').context(crate::i18n::tr(
                "Git 缓存配置异常。",
                "Invalid Git cache configuration.",
            ))?;
            ensure!(
                matches!(
                    k.trim(),
                    "repositoryformatversion"
                        | "filemode"
                        | "bare"
                        | "symlinks"
                        | "ignorecase"
                        | "precomposeunicode"
                        | "logallrefupdates"
                ) && matches!(v.trim(), "true" | "false" | "0"),
                crate::i18n::tr(
                    "非专用 Git 缓存配置。",
                    "This Git cache contains unrelated settings."
                )
            );
            if k.trim() == "bare" {
                bare = v.trim() == "true";
            }
        }
        ensure!(
            bare,
            crate::i18n::tr(
                "Git 缓存不是裸仓库。",
                "The Git cache is not a bare repository."
            )
        );
        Ok(())
    }

    fn inspect(&self, head: &str) -> Result<Snapshot> {
        if head.is_empty() {
            return Ok(Snapshot::new());
        }
        stream(self.git(&["ls-tree", "-rlz", head]), |_, stdout| {
            let mut entries = Snapshot::new();
            let mut line = Vec::new();
            loop {
                line.clear();
                if stdout.by_ref().take(4096).read_until(0, &mut line)? == 0 {
                    break;
                }
                ensure!(
                    line.pop() == Some(0),
                    crate::i18n::tr("Git 对象路径异常。", "Invalid Git object path.")
                );
                let (info, path) =
                    std::str::from_utf8(&line)?
                        .split_once('\t')
                        .context(crate::i18n::tr(
                            "Git 对象信息异常。",
                            "Invalid Git object metadata.",
                        ))?;
                let mut fields = info.split_ascii_whitespace();
                let mode = fields.next();
                let kind = fields.next();
                let oid = fields.next().unwrap_or("");
                let size = fields
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(usize::MAX);
                ensure!(
                    mode == Some("100644")
                        && kind == Some("blob")
                        && is_hex(oid, 40)
                        && size <= MAX_BLOB,
                    crate::i18n::tr(
                        "远端有异常文件类型或文件超过 64 MiB。",
                        "The remote contains an unsupported file type or a file larger than 64 MiB."
                    )
                );
                if matches!(path, "README.md" | ".gitignore" | "LICENSE") {
                    continue;
                }
                ensure!(
                    data_path(path),
                    crate::i18n::tr(
                        "仓库存在无关文件，请使用专用的私有归档仓库。",
                        "The repository contains unrelated files. Use a dedicated private archive repository."
                    )
                );
                entries.insert(path.to_owned(), oid.to_owned());
            }
            ensure!(
                entries.is_empty() || entries.contains_key(VAULT),
                crate::i18n::tr("远端缺少密钥标记。", "The remote key marker is missing.")
            );
            Ok(entries)
        })
    }

    fn authorization(&self) -> Result<(Option<Basic>, String)> {
        if self.local {
            return Ok((
                None,
                self.small(&["-C", &self.remote, "symbolic-ref", "HEAD"])?,
            ));
        }
        Endpoint::parse(&self.remote)?.authorize()
    }

    pub fn pull(&mut self) -> Result<()> {
        self.init()?;
        let (auth, mut branch) = self.authorization()?;
        let refs = self.network(
            &[
                "ls-remote",
                "--symref",
                &self.remote,
                "HEAD",
                "refs/heads/*",
            ],
            auth.as_ref(),
        )?;
        let mut advertised = "";
        if !refs.is_empty() {
            let lines = std::str::from_utf8(&refs)?
                .lines()
                .filter_map(|l| l.strip_suffix("\tHEAD"));
            let mut symref = None;
            for line in lines {
                if let Some(s) = line.strip_prefix("ref: ") {
                    symref = Some(s);
                }
                if is_hex(line, 40) {
                    advertised = line;
                }
            }
            branch = symref
                .context(crate::i18n::tr(
                    "远端无默认分支。",
                    "The remote has no default branch.",
                ))?
                .to_owned();
            ensure!(
                !advertised.is_empty(),
                crate::i18n::tr("无法验证远端 HEAD。", "Could not verify the remote HEAD.")
            );
        }
        ensure!(
            branch.starts_with("refs/heads/")
                && branch
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b)),
            crate::i18n::tr("远端分支名称无效。", "Invalid remote branch name.")
        );
        self.small(&["check-ref-format", &branch])?;
        if !advertised.is_empty()
            && self.head.as_deref() == Some(advertised)
            && self.branch == branch
        {
            return Ok(());
        }
        let mut head = String::new();
        if !advertised.is_empty() {
            let cached = self.small(&["for-each-ref", "--format=%(objectname)", UPSTREAM])?;
            if advertised != cached {
                self.network(
                    &[
                        "fetch",
                        "--quiet",
                        "--no-tags",
                        "--no-recurse-submodules",
                        "--depth=1",
                        &self.remote,
                        &format!("+{branch}:{UPSTREAM}"),
                    ],
                    auth.as_ref(),
                )?;
            }
            head = self.small(&["rev-parse", "--verify", "refs/aichat/upstream^{commit}"])?;
            ensure!(
                is_hex(&head, 40),
                crate::i18n::tr("Git 缓存提交异常。", "Invalid commit in the Git cache.")
            );
        }
        self.entries = self.inspect(&head)?;
        self.head = Some(head);
        self.branch = branch;
        Ok(())
    }

    pub fn snapshot(&self) -> &BTreeMap<String, String> {
        &self.entries
    }

    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        let oid = self.entries.get(path).context(crate::i18n::tr(
            "远端归档文件不存在。",
            "The remote archive file does not exist.",
        ))?;
        let mut data = Vec::new();
        stream(self.git(&["cat-file", "--batch"]), |input, output| {
            read_blob(input, output, oid, &mut data)
        })?;
        Ok(data)
    }

    pub fn files(&self, known: &BTreeMap<String, String>, visitor: &mut Visitor<'_>) -> Result<()> {
        let mut changed = self
            .entries
            .iter()
            .filter(|(path, oid)| known.get(*path) != Some(*oid))
            .peekable();
        if changed.peek().is_none() {
            return Ok(());
        }
        stream(self.git(&["cat-file", "--batch"]), |input, output| {
            let mut buf = Vec::new();
            for (path, oid) in changed {
                read_blob(input, output, oid, &mut buf)?;
                visitor(path, &buf)?;
                if buf.capacity() > 1024 * 1024 {
                    buf = Vec::new();
                }
            }
            Ok(())
        })
    }

    fn commit(&self, parent: Option<&str>, changes: &[(&str, &[u8])]) -> Result<String> {
        let mut suffix = [0u8; 16];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut suffix).map_err(
            |_| {
                anyhow!(crate::i18n::tr(
                    "无法生成提交标识。",
                    "Could not generate a commit ID."
                ))
            },
        )?;
        let reference = format!("refs/aichat/{}", hex::encode(suffix));
        let ts = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        stream(
            self.git(&["fast-import", "--quiet", "--done"]),
            |input, _| {
                let mut input = BufWriter::with_capacity(32 * 1024, input);
                writeln!(
                    input,
                    "commit {reference}\ncommitter AI Chat Sync <sync@localhost> {ts} +0000\ndata 4\nsync"
                )?;
                if let Some(head) = parent.filter(|s| !s.is_empty()) {
                    writeln!(input, "from {head}")?;
                }
                for &(path, payload) in changes {
                    writeln!(input, "M 100644 inline {path}\ndata {}", payload.len())?;
                    input.write_all(payload)?;
                    input.write_all(b"\n")?;
                }
                input.write_all(b"\ndone\n")?;
                input.flush()?;
                Ok(())
            },
        )?;
        let commit = self.small(&["rev-parse", "--verify", &reference])?;
        self.small(&["update-ref", "-d", &reference])?;
        ensure!(
            is_hex(&commit, 40),
            crate::i18n::tr("本地提交异常。", "Invalid local commit.")
        );
        Ok(commit)
    }

    pub fn publish(&mut self, changes: &BTreeMap<String, Vec<u8>>) -> Result<bool> {
        if changes.is_empty() {
            return Ok(false);
        }
        for (path, bytes) in changes {
            ensure!(
                data_path(path) && (1..=MAX_BLOB).contains(&bytes.len()),
                crate::i18n::tr(
                    "只允许密钥标记和不超过 64 MiB 的密文文件。",
                    "Only the key marker and encrypted files up to 64 MiB are allowed."
                )
            );
        }
        if self.head.is_none() {
            self.pull()?;
        }
        let marker = self.entries.get(VAULT).cloned();
        let branch = self.branch.clone();
        ensure!(
            marker.is_some() || changes.contains_key(VAULT),
            crate::i18n::tr("缺少密钥标记。", "Missing key marker.")
        );
        // SHA-1 here is only the file identifier used by a SHA-1-format Git
        // repository. Content authentication is done by the archive layer.
        let ids: Vec<_> = changes
            .iter()
            .map(|(path, data)| {
                let oid = Sha1::new()
                    .chain_update(format!("blob {}\0", data.len()))
                    .chain_update(data)
                    .finalize();
                (
                    path.as_str(),
                    data.as_slice(),
                    self.entries.get(path).cloned(),
                    hex::encode(oid),
                )
            })
            .collect();
        for attempt in 0..4 {
            ensure!(
                self.branch == branch && self.entries.get(VAULT) == marker.as_ref(),
                crate::i18n::tr(
                    "归档密钥标记或默认分支已变化。",
                    "The archive key marker or default branch changed."
                )
            );
            let mut pending = Vec::new();
            for (path, data, original, oid) in &ids {
                let current = self.entries.get(*path);
                if current == Some(oid) {
                    continue;
                }
                ensure!(
                    *path != VAULT || current.is_none(),
                    crate::i18n::tr(
                        "不能覆盖现有的密钥标记。",
                        "An existing key marker cannot be overwritten."
                    )
                );
                ensure!(
                    current == original.as_ref(),
                    crate::i18n::tr(
                        "同一设备的会话已在另一端更改，请检查设备配置。",
                        "A conversation from this device changed elsewhere. Check your device settings."
                    )
                );
                pending.push((*path, *data));
            }
            if pending.is_empty() {
                return Ok(false);
            }
            let commit = self.commit(self.head.as_deref(), &pending)?;
            let auth = if self.local {
                None
            } else {
                self.authorization()?.0
            };
            let result = self.network(
                &[
                    "push",
                    "--quiet",
                    "--no-verify",
                    &self.remote,
                    &format!("{commit}:{}", self.branch),
                ],
                auth.as_ref(),
            );
            if let Err(err) = result {
                if attempt == 3 {
                    return Err(err);
                }
                let previous = self.head.clone();
                self.pull()?;
                if self.head == previous {
                    return Err(err);
                }
                continue;
            }
            self.small(&["update-ref", UPSTREAM, &commit])?;
            for (path, _, _, oid) in ids {
                self.entries.insert(path.to_owned(), oid);
            }
            self.head = Some(commit);
            return Ok(true);
        }
        bail!(crate::i18n::tr(
            "Git 同步重试次数用尽。",
            "Git sync retry limit reached."
        ))
    }
}

fn read_blob(
    input: &mut impl Write,
    output: &mut impl BufRead,
    oid: &str,
    buf: &mut Vec<u8>,
) -> Result<()> {
    writeln!(input, "{oid}")?;
    let mut header = String::new();
    output.take(128).read_line(&mut header)?;
    let mut fields = header.split_ascii_whitespace();
    ensure!(
        fields.next() == Some(oid) && fields.next() == Some("blob"),
        crate::i18n::tr("本地 Git 对象头异常。", "Invalid local Git object header.")
    );
    let size: usize = fields
        .next()
        .context(crate::i18n::tr("对象大小缺失。", "Missing object size."))?
        .parse()?;
    ensure!(
        size <= MAX_BLOB && header.ends_with('\n'),
        crate::i18n::tr("Git 对象过大。", "The Git object is too large.")
    );
    buf.resize(size, 0);
    output.read_exact(buf)?;
    let mut newline = [0];
    output.read_exact(&mut newline)?;
    ensure!(
        newline == [b'\n'],
        crate::i18n::tr("对象流缺少终止符。", "Missing object stream terminator.")
    );
    Ok(())
}

#[cfg(test)]
mod tests;
