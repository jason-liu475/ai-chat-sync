//! Use standard proxy environment variables first. For desktop launches without
//! them, support the Windows user's static HTTP CONNECT proxy for HTTPS hosts.
use std::env;
use windows_sys::{Win32::System::Registry::*, core::w};

const INTERNET: *const u16 = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");

fn read_text(key: *const u16) -> Option<String> {
    let mut text = [0u16; 4096];
    let mut n = size_of_val(&text) as u32;
    // SAFETY: key points to a static NUL-terminated value name. RegGetValueW
    // writes at most the byte count supplied for our aligned UTF-16 buffer.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            INTERNET,
            key,
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut n,
        )
    };
    if rc != 0 {
        return None;
    }
    let end = text.iter().position(|c| *c == 0)?;
    String::from_utf16(&text[..end]).ok()
}

fn select(host: &str, server: &str, bypass: &str) -> Option<String> {
    if bypass.split([';', ',']).map(str::trim).any(|p| {
        let p = p.trim_end_matches(":443");
        p == "*"
            || p.eq_ignore_ascii_case(host)
            || p.strip_prefix("*.")
                .or_else(|| p.strip_prefix('.'))
                .is_some_and(|suffix| {
                    host.eq_ignore_ascii_case(suffix)
                        || host
                            .to_ascii_lowercase()
                            .ends_with(&format!(".{}", suffix.to_ascii_lowercase()))
                })
    }) {
        return None;
    }
    let address = if server.contains('=') {
        server
            .split(';')
            .filter_map(|s| s.split_once('='))
            .find(|(proto, _)| proto.trim().eq_ignore_ascii_case("https"))?
            .1
    } else {
        server
    }
    .trim();
    let address = address.strip_prefix("http://").unwrap_or(address);
    if address.is_empty()
        || !address
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"[]:.-_".contains(&b))
    {
        return None;
    }
    Some(format!("http://{address}"))
}

pub(super) fn system(host: &str) -> Option<String> {
    if ["HTTPS_PROXY", "ALL_PROXY", "HTTP_PROXY"]
        .iter()
        .any(|name| env::var_os(name).is_some())
    {
        return None;
    }
    let mut flag = 0u32;
    let mut n = size_of_val(&flag) as u32;
    // SAFETY: the output pointer is a four-byte DWORD and RRF_RT_REG_DWORD
    // rejects values of other types. Both names are static UTF-16 strings.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            INTERNET,
            w!("ProxyEnable"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut flag as *mut u32).cast(),
            &mut n,
        )
    };
    if rc != 0 || flag != 1 {
        return None;
    }
    let server = read_text(w!("ProxyServer"))?;
    let bypass = read_text(w!("ProxyOverride")).unwrap_or_default();
    let no_proxy = env::var("NO_PROXY").unwrap_or_default();
    select(host, &server, &format!("{bypass};{no_proxy}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_static_https_proxy_and_respect_exclusions() {
        let proxy = "http=local:80; https=127.0.0.1:8899;socks=local:9000";
        assert_eq!(
            select("github.com", proxy, "*.local;<local>").as_deref(),
            Some("http://127.0.0.1:8899")
        );
        assert_eq!(
            select("gitee.com", "localhost:8080", "").as_deref(),
            Some("http://localhost:8080")
        );
        assert!(select("api.github.com", proxy, "github.local,*.github.com").is_none());
        assert!(select("github.com", proxy, "GitHub.com:443").is_none());
        assert!(select("example.com", "http=local:80", "").is_none());
        assert!(select("gitlab.com", "foo:bar@proxy", "").is_none());
    }
}
