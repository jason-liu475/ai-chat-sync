//! A short-lived loopback origin exclusively for the interactive settings page.
//! No files are served. Only a request to the unguessable page URL or an
//! authenticated same-origin JSON action extends the idle timeout.
use anyhow::{Context, Result};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    process::{Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

const IDLE: Duration = Duration::from_secs(15 * 60);
const TIMEOUT: Duration = Duration::from_secs(5);
const CONNECTIONS: usize = 6;
const HEADER_LIMIT: u64 = 16 * 1024;
const BODY_LIMIT: usize = 16 * 1024;
const BAD: &str = "400 Bad Request";
const FORBIDDEN: &str = "403 Forbidden";
const MISSING: &str = "404 Not Found";
const OK: &str = "200 OK";

struct Site {
    host: String,
    origin: String,
    path: String,
}

impl Site {
    fn new(listener: &TcpListener) -> Result<Self> {
        let mut key = [0u8; 32];
        SystemRandom::new().fill(&mut key).map_err(|_| {
            anyhow::anyhow!(crate::i18n::tr(
                "无法生成本机设置页地址",
                "Could not generate the settings page address."
            ))
        })?;
        let host = listener.local_addr()?.to_string();
        Ok(Self {
            origin: format!("http://{host}"),
            host,
            path: format!("/{}/", hex::encode(key)),
        })
    }
}

enum Request {
    Page,
    Action(String, Value),
}

// Set an absolute deadline even if a peer sends one byte per socket timeout.
struct Deadline<'a>(&'a TcpStream, Instant);
impl Read for Deadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let remaining = self.1.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.0.set_read_timeout(Some(remaining))?;
        self.0.read(buf)
    }
}

fn line(input: &mut impl BufRead) -> Result<String, &'static str> {
    let mut s = String::new();
    input.read_line(&mut s).map_err(|_| BAD)?;
    if !s.ends_with("\r\n") {
        return Err(BAD);
    }
    s.truncate(s.len() - 2);
    if s.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
        return Err(BAD);
    }
    Ok(s)
}

fn parse(input: impl BufRead, site: &Site) -> Result<Request, &'static str> {
    // One request per connection. Never accept chunking or ambiguous framing.
    let mut input = input.take(HEADER_LIMIT);
    let first = line(&mut input)?;
    let mut parts = first.split(' ');
    let method = parts.next().ok_or(BAD)?;
    let path = parts.next().ok_or(BAD)?;
    if parts.next() != Some("HTTP/1.1") || parts.next().is_some() {
        return Err(BAD);
    }
    let mut headers = BTreeMap::new();
    loop {
        let text = line(&mut input)?;
        if text.is_empty() {
            break;
        }
        let (name, value) = text.split_once(':').ok_or(BAD)?;
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(BAD);
        }
        let key = name.to_ascii_lowercase();
        match key.as_str() {
            "transfer-encoding" | "content-encoding" | "expect" | "upgrade" => return Err(BAD),
            "host" | "origin" | "content-type" | "content-length" | "sec-fetch-site" => {}
            _ => continue,
        }
        if headers
            .insert(key, value.trim_matches([' ', '\t']).to_owned())
            .is_some()
        {
            return Err(BAD);
        }
    }
    let get = |name: &str| headers.get(name).map(String::as_str);
    let origin = get("origin");
    if get("host") != Some(&site.host) || origin.is_some_and(|s| s != site.origin) {
        return Err(FORBIDDEN);
    }
    let route = path.strip_prefix(&site.path).ok_or(MISSING)?;
    let fetch_site = get("sec-fetch-site");
    if method == "GET" && route.is_empty() {
        if !matches!(fetch_site, None | Some("same-origin" | "none"))
            || !matches!(get("content-length"), None | Some("0"))
        {
            return Err(FORBIDDEN);
        }
        return Ok(Request::Page);
    }
    if method != "POST" {
        return Err("405 Method Not Allowed");
    }
    if origin.is_none() || !matches!(fetch_site, None | Some("same-origin")) {
        return Err(FORBIDDEN);
    }
    let action = route.strip_prefix("api/").ok_or(MISSING)?;
    if !(1..=48).contains(&action.len())
        || !action
            .bytes()
            .all(|b| b.is_ascii_lowercase() || matches!(b, b'-' | b'_'))
    {
        return Err(MISSING);
    }
    let content = get("content-type").unwrap_or_default().to_ascii_lowercase();
    let mut items = content.split(';').map(str::trim);
    if items.next() != Some("application/json")
        || !matches!(items.next(), None | Some("charset=utf-8"))
        || items.next().is_some()
    {
        return Err("415 Unsupported Media Type");
    }
    let length = get("content-length").ok_or("411 Length Required")?;
    if !length.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD);
    }
    let size = length.parse::<usize>().map_err(|_| BAD)?;
    if size > BODY_LIMIT {
        return Err("413 Payload Too Large");
    }
    let mut body = zeroize::Zeroizing::new(vec![0u8; size]);
    input.into_inner().read_exact(&mut body).map_err(|_| BAD)?;
    let data: Value = serde_json::from_slice(&body).map_err(|_| BAD)?;
    if !data.is_object() {
        return Err(BAD);
    }
    Ok(Request::Action(action.to_owned(), data))
}

fn send(mut stream: &TcpStream, status: &str, mime: &str, body: &[u8]) -> io::Result<()> {
    stream.set_write_timeout(Some(TIMEOUT))?;
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {mime}; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\n\
         Cross-Origin-Resource-Policy: same-origin\r\nCross-Origin-Opener-Policy: same-origin\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
         img-src data:; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

type Handler<'a> = dyn Fn(&str, Value) -> Result<Value> + Sync + 'a;

struct Server<'a> {
    site: Site,
    html: &'a str,
    handler: &'a Handler<'a>,
    // Lock only the idle/close state, not the provider's network I/O.
    last: Mutex<Option<Instant>>,
}

impl Server<'_> {
    fn respond(&self, stream: TcpStream) -> io::Result<()> {
        stream.set_nonblocking(false)?;
        let input = BufReader::new(Deadline(&stream, Instant::now() + TIMEOUT));
        let request = match parse(input, &self.site) {
            Ok(r) => r,
            Err(status) => {
                return send(
                    &stream,
                    status,
                    "application/json",
                    crate::i18n::tr(
                        r#"{"ok":false,"error":"请求无效"}"#,
                        r#"{"ok":false,"error":"Invalid request"}"#,
                    )
                    .as_bytes(),
                );
            }
        };
        let close = matches!(&request, Request::Action(name, _) if name == "close");
        {
            let mut last = self.last.lock().unwrap();
            if last.is_none() {
                return Ok(());
            }
            *last = (!close).then(Instant::now);
        }
        let Request::Action(action, data) = request else {
            return send(&stream, OK, "text/html", self.html.as_bytes());
        };
        let result = if close {
            Ok(json!({"closed": true}))
        } else {
            (self.handler)(&action, data)
        };
        let response = match result {
            Ok(value) => json!({"ok": true, "data": value}),
            Err(error) => json!({"ok": false, "error": error.to_string()}),
        };
        send(
            &stream,
            OK,
            "application/json",
            &serde_json::to_vec(&response)?,
        )
    }

    fn run(&self, listener: TcpListener, idle: Duration) -> io::Result<()> {
        listener.set_nonblocking(true)?;
        thread::scope(|scope| {
            let mut workers: Vec<thread::ScopedJoinHandle<'_, ()>> = Vec::new();
            loop {
                {
                    let mut last = self.last.lock().unwrap();
                    if last.is_none_or(|t| t.elapsed() >= idle) {
                        // A previously accepted socket might still be reading its headers.
                        *last = None;
                        break;
                    }
                }
                workers.retain(|w| !w.is_finished());
                if workers.len() < CONNECTIONS {
                    match listener.accept() {
                        Ok((stream, peer)) => {
                            if peer.ip().is_loopback() {
                                workers.push(thread::Builder::new().spawn_scoped(
                                    scope,
                                    move || {
                                        let _ = self.respond(stream);
                                    },
                                )?);
                            }
                            continue;
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e),
                    }
                }
                thread::sleep(Duration::from_millis(35));
            }
            drop(listener);
            Ok(())
        })
    }
}

fn print_address(url: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{url}")?;
    out.flush()
}

fn open_browser(url: &str) -> io::Result<std::process::Child> {
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let root = std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?;
        let mut cmd = Command::new(std::path::PathBuf::from(root).join("System32/rundll32.exe"));
        cmd.arg("url.dll,FileProtocolHandler")
            .creation_flags(0x08000000);
        cmd
    };
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("/usr/bin/open");
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut cmd = Command::new("xdg-open");
    for name in [
        "GITEE_TOKEN",
        "GITHUB_TOKEN",
        "GITLAB_TOKEN",
        "GIT_CONFIG_VALUE_0",
    ] {
        cmd.env_remove(name);
    }
    cmd.arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

/// Start the settings page on demand. The handler should return display-safe errors only.
pub fn serve<F>(html: &str, open: bool, handler: F) -> Result<()>
where
    F: Fn(&str, Value) -> Result<Value> + Send + Sync + 'static,
{
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context(crate::i18n::tr(
        "无法打开本机设置页端口",
        "Could not open a port for the local settings page.",
    ))?;
    let site = Site::new(&listener)?;
    let url = format!("{}{}", site.origin, site.path);
    if open && let Ok(mut child) = open_browser(&url) {
        // Some desktop openers stay attached to their browser until its final window closes.
        thread::Builder::new().spawn(move || {
            if !child.wait().is_ok_and(|status| status.success()) {
                let _ = print_address(&url);
            }
        })?;
    } else {
        print_address(&url)?;
    }
    Server {
        site,
        html,
        handler: &handler,
        last: Mutex::new(Some(Instant::now())),
    }
    .run(listener, IDLE)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn site() -> Site {
        Site {
            host: "127.0.0.1:3907".into(),
            origin: "http://127.0.0.1:3907".into(),
            path: "/random/".into(),
        }
    }

    fn post(site: &Site, action: &str) -> String {
        format!(
            "POST {}api/{action} HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\n\
             Sec-Fetch-Site: same-origin\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}",
            site.path, site.host, site.origin,
        )
    }

    fn reject(data: &str, code: &str) {
        assert_eq!(parse(data.as_bytes(), &site()).err(), Some(code));
    }

    #[test]
    fn rejects_cross_origin_and_unexpected_routes() {
        let good = post(&site(), "status");
        assert!(matches!(parse(good.as_bytes(), &site()),
            Ok(Request::Action(a, v)) if a == "status" && v == json!({})));
        reject(
            &good.replace("Host: 127.0.0.1", "Host: other.invalid"),
            FORBIDDEN,
        );
        reject(&good.replace(&site().origin, "null"), FORBIDDEN);
        reject(
            &good.replace(&site().origin, "http://127.0.0.1:3908"),
            FORBIDDEN,
        );
        reject(&good.replace("Origin: ", "Ignore: "), FORBIDDEN);
        reject(&good.replace("same-origin", "cross-site"), FORBIDDEN);
        reject(&good.replace("random/", ""), MISSING);
        reject(&good.replace("api/status", "api/../close"), MISSING);
        reject(&good.replace("status", "status?token=abc"), MISSING);
        reject(&good.replace("POST ", "GET "), "405 Method Not Allowed");
        reject(
            &good.replace("application/json", "text/plain"),
            "415 Unsupported Media Type",
        );
        reject(
            "GET /random/ HTTP/1.1\r\nHost: 127.0.0.1:3907\r\nSec-Fetch-Site: cross-site\r\n\r\n",
            FORBIDDEN,
        );
    }

    #[test]
    fn rejects_ambiguous_missing_and_excessive_request_bodies() {
        let good = post(&site(), "create");
        for invalid in [
            "host: 127.0.0.1:3907",
            "ORIGIN: http://127.0.0.1:3907",
            "content-length: 3",
            "Content-Type: text/plain",
            "Transfer-Encoding: chunked",
            "Content-Encoding: gzip",
            "bad : abc",
        ] {
            reject(&good.replace("Host:", &format!("{invalid}\r\nHost:")), BAD);
        }
        reject(
            &good.replace("Length: 2", "Length: 16385"),
            "413 Payload Too Large",
        );
        reject(
            &good.replace("Content-Length: 2\r\n", ""),
            "411 Length Required",
        );
        reject(&good.replace("Length: 2", "Length: 3"), BAD);
        reject(&good.replace("{}", "[]"), BAD);
        reject(&good.replace("{}", "{x"), BAD);
        reject(
            &good.replace("Host:", &format!("A: {}\r\nHost:", "a".repeat(17000))),
            BAD,
        );
    }

    #[test]
    fn idle_session_expires() -> Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let server = Server {
            site: Site::new(&listener)?,
            html: "",
            handler: &|_, _| unreachable!(),
            last: Mutex::new(Some(Instant::now())),
        };
        server.run(listener, Duration::from_millis(20))?;
        assert!(server.last.lock().unwrap().is_none());
        Ok(())
    }

    #[test]
    fn loopback_session_ends_on_close() -> Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let site = Site::new(&listener)?;
        assert_ne!(site.path, Site::new(&listener)?.path);
        let calls = AtomicUsize::new(0);
        let handler = |action: &str, _: Value| {
            calls.fetch_add(1, Ordering::SeqCst);
            if action == "status" {
                return Ok(json!({"ready":true}));
            }
            anyhow::bail!("请检查仓库地址")
        };
        let page = Server {
            site,
            html: "本机仓库",
            handler: &handler,
            last: Mutex::new(Some(Instant::now())),
        };
        let site = &page.site;
        let request = |text: &str| -> io::Result<String> {
            let mut client = TcpStream::connect(&site.host)?;
            client.set_read_timeout(Some(TIMEOUT))?;
            client.write_all(text.as_bytes())?;
            let mut response = String::new();
            client.read_to_string(&mut response)?;
            Ok(response)
        };
        thread::scope(|scope| -> Result<()> {
            let worker = scope.spawn(|| page.run(listener, TIMEOUT));
            let html = request(&format!(
                "GET {} HTTP/1.1\r\nHost: {}\r\n\r\n",
                site.path, site.host
            ))?;
            for field in [
                "HTTP/1.1 200 OK",
                "Cache-Control: no-store",
                "Referrer-Policy: no-referrer",
                "frame-ancestors 'none'",
                "connect-src 'self'",
                "X-Frame-Options: DENY",
            ] {
                assert!(html.contains(field));
            }
            assert!(html.ends_with("本机仓库"));
            let bad = post(site, "close").replace(&site.origin, "null");
            assert!(request(&bad)?.starts_with("HTTP/1.1 403"));
            for (action, expected) in [
                ("status", json!({"ok":true,"data":{"ready":true}})),
                ("fail", json!({"ok":false,"error":"请检查仓库地址"})),
                ("close", json!({"ok":true,"data":{"closed":true}})),
            ] {
                let result = request(&post(site, action))?;
                let body = result.split_once("\r\n\r\n").unwrap().1;
                assert_eq!(serde_json::from_str::<Value>(body)?, expected);
            }
            worker.join().unwrap()?;
            Ok(())
        })?;
        assert!(page.last.lock().unwrap().is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        Ok(())
    }
}
