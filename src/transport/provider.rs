//! Personal, empty, private repositories. No archive data passes through this API.
use super::{
    auth::{Api, Endpoint, segment},
    validate_remote,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};

fn host(provider: &str) -> Result<&'static str> {
    match provider {
        "gitee" => Ok("gitee.com"),
        "github" => Ok("github.com"),
        "gitlab" => Ok("gitlab.com"),
        _ => bail!(crate::i18n::tr(
            "请选择 Gitee、GitHub 或 GitLab。",
            "Choose Gitee, GitHub or GitLab."
        )),
    }
}

/// Derive all display URLs locally from the allowlisted Git address.
pub fn describe_remote(remote: &str) -> Result<Value> {
    let e = Endpoint::parse(remote)?;
    Ok(json!({
        "provider": e.host.trim_end_matches(".com"),
        "slug": e.slug,
        "remote": validate_remote(remote)?,
        "web_url": format!("https://{}/{}", e.host, e.slug)
    }))
}

/// Attest privacy and identity without fetching a Git tree or pushing any data.
pub fn verify_private(remote: &str) -> Result<()> {
    let e = Endpoint::parse(remote)?;
    let (_, api) = Api::load(e.host, Some(e.slug))?;
    let (status, bytes) = api.request(&e.api_path(), None)?;
    e.private_branch(status, &bytes)?;
    Ok(())
}

type Request<'a> = dyn FnMut(&str, Option<&Value>) -> Result<(u16, Vec<u8>)> + 'a;

fn login(host: &str, request: &mut Request<'_>) -> Result<String> {
    let (status, bytes) = request("/user", None)?;
    ensure!(
        status == 200,
        if crate::i18n::is_zh() {
            format!("无法核实 {host} 的当前账号（HTTP {status}），请检查令牌和用户信息读取权限。")
        } else {
            format!(
                "Could not verify the current account on {host} (HTTP {status}). Check your token and permission to read account details."
            )
        }
    );
    let field = if host == "gitlab.com" {
        "username"
    } else {
        "login"
    };
    let meta: Value = serde_json::from_slice(&bytes).map_err(|_| {
        anyhow!(crate::i18n::tr(
            "无法解析平台账号信息。",
            "Could not parse account information."
        ))
    })?;
    let account = meta[field]
        .as_str()
        .filter(|s| segment(s))
        .context(crate::i18n::tr(
            "平台未返回可识别的账号路径。",
            "The provider did not return a valid account name.",
        ))?;
    Ok(account.to_owned())
}

pub fn account(provider: &str) -> Result<String> {
    let host = host(provider)?;
    let (_, api) = Api::load(host, None)?;
    login(host, &mut |path, body| api.request(path, body))
}

fn check_name(name: &str, expected_account: &str) -> Result<()> {
    ensure!(
        segment(name)
            && name.len() <= 100
            && name.as_bytes()[0].is_ascii_alphanumeric()
            && !name.to_ascii_lowercase().ends_with(".git"),
        crate::i18n::tr(
            "仓库名应为 1–100 个英文字母、数字、点、短横线或下划线。以字母或数字开头，不能含连续点或以点、.git 结尾。",
            "Use 1–100 letters, numbers, dots, hyphens or underscores. Start with a letter or number. Avoid consecutive dots and names ending in a dot or .git."
        )
    );
    ensure!(
        segment(expected_account),
        crate::i18n::tr("请先核实当前账号。", "Verify the current account first.")
    );
    Ok(())
}

pub fn create_private(provider: &str, name: &str, expected_account: &str) -> Result<String> {
    let host = host(provider)?;
    check_name(name, expected_account)?;
    let (_, api) = Api::load(host, None)?;
    create(host, name, expected_account, &mut |path, body| {
        api.request(path, body)
    })
}

fn create(
    host: &str,
    name: &str,
    expected_account: &str,
    request: &mut Request<'_>,
) -> Result<String> {
    let owner = login(host, request)?;
    ensure!(
        owner == expected_account,
        crate::i18n::tr(
            "登录账号已变化，请重新核对账号后再创建。",
            "The signed-in account changed. Verify it again before creating the repository."
        )
    );
    let remote = format!("https://{host}/{owner}/{name}.git");
    let endpoint = Endpoint::parse(&remote)?;
    let (path, payload) = match host {
        "github.com" => (
            "/user/repos",
            json!({"name": name, "private": true, "auto_init": false}),
        ),
        "gitee.com" => (
            "/user/repos",
            json!({"name": name, "path": name, "namespace": owner, "private": true, "auto_init": false}),
        ),
        "gitlab.com" => (
            "/projects",
            json!({"name": name, "path": name, "visibility": "private", "initialize_with_readme": false}),
        ),
        _ => unreachable!(),
    };
    // A timeout may follow a successful creation. Never repeat the POST and
    // never silently bind to a pre-existing repository after a name conflict.
    let recover = || {
        anyhow!(if crate::i18n::is_zh() {
            format!(
                "未能确认私有仓库创建结果。请在平台检查 {remote}，如果已建好，请选择已有仓库验证。"
            )
        } else {
            format!(
                "Could not confirm repository creation. Check {remote} on the provider’s site. If it exists, connect it as an existing repository."
            )
        })
    };
    let (status, created) = request(path, Some(&payload)).map_err(|_| recover())?;
    match status {
        201 => (),
        401 | 403 => bail!(if crate::i18n::is_zh() {
            format!("无法创建私有仓库（HTTP {status}），请检查当前账号和令牌的建仓权限。")
        } else {
            format!(
                "Could not create a private repository (HTTP {status}). Check your account and token permissions."
            )
        }),
        400 | 409 | 422 => {
            bail!(if crate::i18n::is_zh() {
                format!("仓库名不可用或已存在（HTTP {status}）。请更换名称，或选择已有仓库验证。")
            } else {
                format!(
                    "This repository name is unavailable or already taken (HTTP {status}). Try a different name or connect an existing repository."
                )
            })
        }
        _ => return Err(recover()),
    }
    endpoint
        .private_branch(200, &created)
        .map_err(|_| recover())?;
    let (status, verified) = request(&endpoint.api_path(), None).map_err(|_| recover())?;
    endpoint
        .private_branch(status, &verified)
        .map_err(|_| recover())?;
    Ok(remote)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_addresses_are_local_and_credential_free() -> Result<()> {
        for (raw, provider, slug, canonical, web) in [
            (
                "git@gitee.com:me/history",
                "gitee",
                "me/history",
                "git@gitee.com:me/history.git",
                "https://gitee.com/me/history",
            ),
            (
                "https://github.com/Me/notes.git/",
                "github",
                "Me/notes",
                "https://github.com/Me/notes.git",
                "https://github.com/Me/notes",
            ),
            (
                "git@gitlab.com:x/y/z.git",
                "gitlab",
                "x/y/z",
                "git@gitlab.com:x/y/z.git",
                "https://gitlab.com/x/y/z",
            ),
        ] {
            assert_eq!(
                describe_remote(raw)?,
                json!({"provider":provider, "slug":slug, "remote":canonical, "web_url":web})
            );
        }
        let err = describe_remote("https://secret@github.com/me/repo").unwrap_err();
        assert!(!err.to_string().contains("secret"));
        Ok(())
    }

    #[test]
    fn no_external_call_for_invalid_input() {
        assert!(account("other").is_err());
        for bad in [
            "",
            "../other",
            ".notes",
            "a..b",
            "-b",
            "name.git",
            "name.GIT",
            "repo.",
            "a/b",
            "my name",
            "n?x",
            &"x".repeat(101),
        ] {
            assert!(create_private("github", bad, "me").is_err());
        }
        assert!(create_private("gitlab", "repo", "a/b").is_err());
        assert!(verify_private("https://localhost:5000/a/b").is_err());
    }

    #[test]
    fn create_all_providers_and_verify_privacy() -> Result<()> {
        for host in ["gitee.com", "github.com", "gitlab.com"] {
            let gitlab = host == "gitlab.com";
            let mut calls = 0;
            let record = if gitlab {
                json!({"visibility":"private", "path_with_namespace":"me/history", "http_url_to_repo":"https://gitlab.com/me/history.git"})
            } else {
                json!({"private":true, "full_name":"me/history", "html_url":format!("https://{host}/me/history")})
            };
            let url = create(host, "history", "me", &mut |path, body| {
                calls += 1;
                match calls {
                    1 => {
                        assert_eq!((path, body), ("/user", None));
                        Ok((
                            200,
                            if gitlab {
                                br#"{"username":"me"}"#.to_vec()
                            } else {
                                br#"{"login":"me"}"#.to_vec()
                            },
                        ))
                    }
                    2 => {
                        assert_eq!(path, if gitlab { "/projects" } else { "/user/repos" });
                        let body = body.unwrap();
                        assert_eq!(body["name"], "history");
                        if gitlab {
                            assert_eq!(body["visibility"], "private");
                            assert_eq!(body["initialize_with_readme"], false);
                        } else {
                            assert_eq!(body["private"], true);
                            assert_eq!(body["auto_init"], false);
                            assert!(body.get("public").is_none());
                        }
                        if host == "gitee.com" {
                            assert_eq!(body["namespace"], "me");
                        }
                        Ok((201, serde_json::to_vec(&record)?))
                    }
                    3 => {
                        assert_eq!(
                            path,
                            if gitlab {
                                "/projects/me%2Fhistory"
                            } else {
                                "/repos/me/history"
                            }
                        );
                        assert!(body.is_none());
                        Ok((200, serde_json::to_vec(&record)?))
                    }
                    _ => unreachable!(),
                }
            })?;
            assert_eq!(calls, 3);
            assert_eq!(url, format!("https://{host}/me/history.git"));
        }
        Ok(())
    }

    #[test]
    fn identity_change_stops_before_post() {
        let mut calls = 0;
        assert!(
            create("github.com", "notes", "alice", &mut |path, body| {
                calls += 1;
                assert_eq!((path, body), ("/user", None));
                Ok((200, br#"{"login":"bob"}"#.to_vec()))
            })
            .is_err()
        );
        assert_eq!(calls, 1);
    }

    #[test]
    fn never_retry_or_accept_unconfirmed_repositories() {
        let good = json!({"full_name":"me/history","private":true});
        for (status, response, readback) in [
            (422, good.clone(), good.clone()),
            (307, good.clone(), good.clone()),
            (
                201,
                json!({"private":false,"full_name":"me/history"}),
                good.clone(),
            ),
            (
                201,
                json!({"private":true,"full_name":"me/other"}),
                good.clone(),
            ),
            (
                201,
                json!({"private":true,"full_name":"me/history","clone_url":"https://secret@github.com/me/history"}),
                good.clone(),
            ),
            (
                201,
                good.clone(),
                json!({"private":true,"full_name":"me/history","html_url":"https://gitee.com/me/history"}),
            ),
            (
                201,
                good.clone(),
                json!({"private":false,"full_name":"me/history"}),
            ),
            (
                201,
                good.clone(),
                json!({"private":true,"full_name":"other/history"}),
            ),
            (500, good.clone(), good.clone()),
        ] {
            let mut posts = 0;
            let err = create("github.com", "history", "me", &mut |path, body| {
                if path == "/user" {
                    return Ok((200, br#"{"login":"me"}"#.to_vec()));
                }
                if body.is_some() {
                    posts += 1;
                    if status == 500 {
                        bail!("secret")
                    }
                    return Ok((status, serde_json::to_vec(&response)?));
                }
                Ok((200, serde_json::to_vec(&readback)?))
            })
            .unwrap_err();
            assert_eq!(posts, 1);
            assert!(!format!("{err:#}").contains("secret"));
        }
    }
}
