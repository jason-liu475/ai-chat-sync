//! Only these providers can attest that a destination repository is private.
use anyhow::{Context, Result, anyhow, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{env, path::Path, process::Command, time::Duration};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use zeroize::Zeroizing;

// Share the archive's ring dependency, leaving normal WebPKI verification enabled.
fn tls_config() -> TlsConfig {
    // rustls 0.23.48 deprecated this backend for its lack of hybrid PQ key
    // exchange. Keep one crypto backend in the binary. The API handles
    // account and repository metadata. Git handles the data connection.
    #[allow(
        deprecated,
        reason = "Explicit ring backend shared with local encryption"
    )]
    let provider = rustls::crypto::ring::default_provider();
    TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(provider.into())
        .build()
}

pub(super) struct Endpoint<'a> {
    pub host: &'a str,
    pub slug: &'a str,
    pub ssh: bool,
}

pub(super) fn segment(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && !s.starts_with('.')
        && !s.ends_with('.')
        && !s.ends_with(".git")
        && !s.contains("..")
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

impl<'a> Endpoint<'a> {
    pub fn parse(remote: &'a str) -> Result<Self> {
        let bad = || {
            anyhow!(crate::i18n::tr(
                "请使用 Gitee、GitHub 或 GitLab.com 的 HTTPS 或 git@ SSH 仓库地址，禁止在地址中包含凭据。",
                "Use an HTTPS or git@ SSH repository URL for Gitee, GitHub or GitLab.com. Do not include credentials."
            ))
        };
        let (host, path, ssh) = if let Some(url) = remote.strip_prefix("https://") {
            let (host, path) = url.split_once('/').ok_or_else(bad)?;
            (host, path, false)
        } else {
            let (host, path) = remote
                .strip_prefix("git@")
                .and_then(|s| s.split_once(':'))
                .ok_or_else(bad)?;
            (host, path, true)
        };
        let path = path.strip_suffix('/').unwrap_or(path);
        let slug = path.strip_suffix(".git").unwrap_or(path);
        let n = slug.split('/').count();
        if !matches!(host, "github.com" | "gitee.com" | "gitlab.com")
            || !(n == 2 || host == "gitlab.com" && (3..=20).contains(&n))
            || !slug.split('/').all(segment)
        {
            return Err(bad());
        }
        Ok(Self { host, slug, ssh })
    }

    pub(super) fn api_path(&self) -> String {
        if self.host == "gitlab.com" {
            format!("/projects/{}", self.slug.replace('/', "%2F"))
        } else {
            format!("/repos/{}", self.slug)
        }
    }

    pub(super) fn private_branch(&self, status: u16, data: &[u8]) -> Result<String> {
        ensure!(
            status == 200,
            if crate::i18n::is_zh() {
                format!(
                    "无法确认 {} 私有仓库权限（HTTP {status}），请检查令牌及地址。",
                    self.host
                )
            } else {
                format!(
                    "Could not verify private repository access on {} (HTTP {status}). Check the token and address.",
                    self.host
                )
            }
        );
        let meta: Value = serde_json::from_slice(data).map_err(|_| {
            anyhow!(crate::i18n::tr(
                "无法解析仓库权限信息。",
                "Could not parse repository permissions."
            ))
        })?;
        let (key, private) = if self.host == "gitlab.com" {
            ("path_with_namespace", meta["visibility"] == "private")
        } else {
            (
                "full_name",
                meta["private"] == true
                    && meta["public"] != true
                    && meta["internal"] != true
                    && meta.get("visibility").is_none_or(|v| v == "private"),
            )
        };
        ensure!(
            private
                && meta.get("private").is_none_or(|v| v == true)
                && meta.get("public").is_none_or(|v| v == false || v == 0)
                && meta.get("internal").is_none_or(|v| v == false)
                && meta[key]
                    .as_str()
                    .is_some_and(|x| x.eq_ignore_ascii_case(self.slug)),
            crate::i18n::tr(
                "仓库标识不匹配或未确认私有，已停止同步。",
                "Sync stopped. The repository ID did not match or private visibility could not be verified."
            )
        );
        // Never navigate to, or send credentials to, a returned URL. A response
        // advertising a different origin or path must not be accepted either.
        for field in [
            "html_url",
            "web_url",
            "clone_url",
            "http_url_to_repo",
            "ssh_url",
            "ssh_url_to_repo",
        ] {
            if let Some(url) = meta.get(field) {
                let same = url
                    .as_str()
                    .and_then(|s| Endpoint::parse(s).ok())
                    .is_some_and(|e| e.host == self.host && e.slug.eq_ignore_ascii_case(self.slug));
                ensure!(
                    same,
                    crate::i18n::tr(
                        "平台返回的仓库地址与预期不符。",
                        "The provider returned an unexpected repository address."
                    )
                );
            }
        }
        let default = if self.host == "gitee.com" {
            "master"
        } else {
            "main"
        };
        let branch = meta["default_branch"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(default);
        Ok(format!("refs/heads/{branch}"))
    }

    pub fn authorize(&self) -> Result<(Option<Basic>, String)> {
        let (user, api) = Api::load(self.host, Some(self.slug))?;
        let (status, data) = api.request(&self.api_path(), None)?;
        let branch = self.private_branch(status, &data)?;
        let auth = (!self.ssh).then(|| Basic::new(self.host, &user, &api.token));
        Ok((auth, branch))
    }
}

// One credential snapshot per operation, shared by the account lookup,
// create request and private status check. Never include secrets in URLs.
pub(super) struct Api<'a> {
    host: &'a str,
    token: Zeroizing<String>,
    agent: ureq::Agent,
}

fn api_target(host: &str, token: &str) -> (&'static str, &'static str, Zeroizing<String>) {
    let (base, header, value) = match host {
        "github.com" => (
            "https://api.github.com",
            "Authorization",
            format!("Bearer {token}"),
        ),
        "gitee.com" => (
            "https://gitee.com/api/v5",
            "Authorization",
            format!("token {token}"),
        ),
        "gitlab.com" => (
            "https://gitlab.com/api/v4",
            "PRIVATE-TOKEN",
            token.to_owned(),
        ),
        _ => unreachable!(),
    };
    (base, header, Zeroizing::new(value))
}

impl<'a> Api<'a> {
    pub(super) fn load(host: &'a str, slug: Option<&str>) -> Result<(String, Self)> {
        let provider = host.split('.').next().unwrap().to_ascii_uppercase();
        let mut user = env::var(format!("{provider}_USERNAME"))
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                slug.unwrap_or_default()
                    .split('/')
                    .next()
                    .unwrap()
                    .to_owned()
            });
        let mut token = Zeroizing::new(env::var(format!("{provider}_TOKEN")).unwrap_or_default());
        if token.is_empty() {
            let home = dirs::home_dir().ok_or_else(|| {
                anyhow!(crate::i18n::tr(
                    "找不到 Git 用户目录。",
                    "Could not locate the Git user home directory."
                ))
            })?;
            let mut cmd = super::base_cmd(&home);
            // Only the credential lookup sees global/system Git settings. Never
            // inherit configuration from the project where an MCP client ran.
            cmd.env(
                "GIT_CEILING_DIRECTORIES",
                home.parent().unwrap_or(Path::new("/")),
            )
            .args(["-c", "credential.interactive=never", "credential", "fill"]);
            let input = match slug {
                Some(s) => format!("url=https://{host}/{s}.git\n\n"),
                None => format!("protocol=https\nhost={host}\n\n"),
            };
            if let Ok(data) = super::run_timed(cmd, input.as_bytes(), 20, 64 * 1024) {
                let data = Zeroizing::new(data);
                let fields = std::str::from_utf8(&data).unwrap_or("");
                for line in fields.lines() {
                    if let Some(s) = line.strip_prefix("username=").filter(|v| !v.is_empty()) {
                        user = s.to_owned();
                    } else if let Some(t) = line.strip_prefix("password=") {
                        token = Zeroizing::new(t.to_owned());
                    }
                }
            }
        }
        ensure!(
            !token.is_empty()
                && token.len() <= 16384
                && token.bytes().all(|c| c.is_ascii_graphic())
                && !user.contains(':')
                && !user.chars().any(char::is_control),
            if crate::i18n::is_zh() {
                format!("请配置 {provider}_TOKEN 或 {host} 的 Git 凭据。")
            } else {
                format!("Set {provider}_TOKEN or configure Git credentials for {host}.")
            }
        );
        let cfg = ureq::Agent::config_builder()
            .tls_config(tls_config())
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(20)));
        #[cfg(windows)]
        let cfg = if let Some(proxy) = super::proxy::system(if host == "github.com" {
            "api.github.com"
        } else {
            host
        }) {
            cfg.proxy(Some(ureq::Proxy::new(&proxy).map_err(|_| {
                anyhow!(crate::i18n::tr(
                    "系统代理异常，请设置 HTTPS_PROXY。",
                    "Invalid system proxy. Set HTTPS_PROXY."
                ))
            })?))
        } else {
            cfg
        };
        Ok((
            user,
            Self {
                host,
                token,
                agent: cfg.build().into(),
            },
        ))
    }

    pub(super) fn request(&self, path: &str, post: Option<&Value>) -> Result<(u16, Vec<u8>)> {
        use ureq::http::{HeaderValue, Request};
        let (base, key, value) = api_target(self.host, &self.token);
        let mut auth = HeaderValue::from_str(&value).context(crate::i18n::tr(
            "认证信息格式无效",
            "Invalid credentials format.",
        ))?;
        auth.set_sensitive(true);
        let req = Request::builder()
            .uri(format!("{base}{path}"))
            .header("User-Agent", "ai-chat-sync")
            .header("Cache-Control", "no-cache")
            .header("Accept", "application/json")
            .header(key, auth);
        let mut response = match post {
            Some(v) => self.agent.run(
                req.method("POST")
                    .header("Content-Type", "application/json")
                    .body(serde_json::to_vec(v)?)?,
            ),
            None => self.agent.run(req.method("GET").body(())?),
        }
        .map_err(|_| {
            anyhow!(if crate::i18n::is_zh() {
                format!("无法访问 {} API，请检查网络和代理配置。", self.host)
            } else {
                format!(
                    "Could not reach the {} API. Check the network and proxy settings.",
                    self.host
                )
            })
        })?;
        let code = response.status().as_u16();
        if !matches!(code, 200 | 201) {
            return Ok((code, Vec::new()));
        }
        let data = response
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .map_err(|_| {
                anyhow!(crate::i18n::tr(
                    "无法读取仓库权限信息。",
                    "Could not read repository permissions."
                ))
            })?;
        Ok((code, data))
    }
}

pub(super) struct Basic {
    key: String,
    header: Zeroizing<String>,
}

impl Basic {
    pub fn new(host: &str, user: &str, token: &str) -> Self {
        let raw = Zeroizing::new(format!("{user}:{token}"));
        let mut header = Zeroizing::new(String::from("Authorization: Basic "));
        STANDARD.encode_string(raw.as_bytes(), &mut header);
        Self {
            key: format!("http.https://{host}/.extraHeader"),
            header,
        }
    }

    pub fn apply(&self, cmd: &mut Command) {
        cmd.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", &self.key)
            .env("GIT_CONFIG_VALUE_0", self.header.as_str());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_verification_enabled_with_explicit_provider() {
        let cfg = tls_config();
        assert!(!cfg.disable_verification());
        assert!(cfg.unversioned_rustls_crypto_provider().is_some());
        assert!(matches!(cfg.root_certs(), RootCerts::WebPki));
    }

    #[test]
    fn empty_gitee_repository_can_lack_default_branch() {
        let e = Endpoint::parse("https://gitee.com/a/b").unwrap();
        for value in [
            serde_json::Value::Null,
            serde_json::json!(""),
            serde_json::json!(" "),
        ] {
            let info = serde_json::json!({"private":true,"full_name":"a/b","default_branch":value});
            assert_eq!(
                e.private_branch(200, &serde_json::to_vec(&info).unwrap())
                    .unwrap(),
                "refs/heads/master"
            );
        }
    }

    #[test]
    fn provider_contracts_and_privacy() {
        let cases = [
            (
                "git@gitee.com:a/b.git",
                "https://gitee.com/api/v5/repos/a/b",
                "Authorization",
                "token T",
                r#"{"private":true,"full_name":"a/b","default_branch":"work"}"#,
            ),
            (
                "https://github.com/a/b",
                "https://api.github.com/repos/a/b",
                "Authorization",
                "Bearer T",
                r#"{"private":true,"full_name":"A/B","default_branch":"work"}"#,
            ),
            (
                "https://gitlab.com/a/team/b",
                "https://gitlab.com/api/v4/projects/a%2Fteam%2Fb",
                "PRIVATE-TOKEN",
                "T",
                r#"{"visibility":"private","path_with_namespace":"a/team/b","default_branch":"work"}"#,
            ),
        ];
        for (addr, url, header, value, json) in cases {
            let e = Endpoint::parse(addr).unwrap();
            let api = api_target(e.host, "T");
            assert_eq!(format!("{}{}", api.0, e.api_path()), url);
            assert_eq!(api.1, header);
            assert_eq!(api.2.as_str(), value);
            assert_eq!(
                e.private_branch(200, json.as_bytes()).unwrap(),
                "refs/heads/work"
            );
            for code in [301, 403, 404, 500] {
                assert!(e.private_branch(code, json.as_bytes()).is_err());
            }
            for bad in [
                r#"{"private":true,"full_name":"other/repo"}"#,
                r#"{"private":"true","full_name":"a/b"}"#,
                r#"{"visibility":"internal","path_with_namespace":"a/team/b","private":true,"full_name":"a/b"}"#,
                r#"{"private":false,"full_name":"a/b"}"#,
                "null",
                "{}",
            ] {
                assert!(e.private_branch(200, bad.as_bytes()).is_err());
            }
        }
    }
}
