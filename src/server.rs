//! Loopback-only UI and API. Routes come from a fixed table, never from disk.
//! No cookies, CORS, network listener on other interfaces, or request logs.
use crate::{
    project_profile::{Profile, Store},
    providers,
    scheduler::{self, Scheduler, MAX_AGENTS},
};
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const ICON: &str = include_str!("../assets/orbit.svg");
const INDEX: &str = include_str!("../ui/index.html");
const STYLES: &str = include_str!("../ui/styles.css");
const APPLICATION: &str = include_str!("../ui/app.js");
const MOTION: &str = include_str!("../ui/motion.js");
const MAX_BODY: usize = 96 * 1024;
const MAX_HEADER: usize = 16 * 1024;
const MAX_CLIENTS: usize = 16;
const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'; object-src 'none'";

pub struct Server {
    socket: TcpListener,
    state: Arc<Session>,
}

struct Session {
    token: String,
    host: String,
    origin: String,
    scheduler: Scheduler,
    profiles: Store,
    launch_gate: Mutex<()>,
    quit: AtomicBool,
    clients: AtomicUsize,
    last_active: Mutex<Instant>,
}

struct ClientGuard(Arc<Session>);
impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Server {
    pub fn new(port: u16) -> io::Result<Self> {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let host = socket.local_addr()?.to_string();
        socket.set_nonblocking(true)?;
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret)
            .map_err(|_| io::Error::other("Недоступен системный генератор случайных чисел."))?;
        use std::fmt::Write as _;
        let token = secret
            .iter()
            .fold(String::with_capacity(64), |mut output, b| {
                let _ = write!(output, "{b:02x}");
                output
            });
        let origin = format!("http://{host}");
        Ok(Self {
            socket,
            state: Arc::new(Session {
                host,
                origin,
                token,
                scheduler: Scheduler::default(),
                profiles: Store::open(),
                launch_gate: Mutex::new(()),
                quit: AtomicBool::new(false),
                clients: AtomicUsize::new(0),
                last_active: Mutex::new(Instant::now()),
            }),
        })
    }

    pub fn url(&self) -> String {
        format!("{}/", self.state.origin)
    }

    pub fn serve(self) -> io::Result<()> {
        let s = &self.state;
        while !s.quit.load(Ordering::Acquire) {
            if s.last_active.lock().unwrap().elapsed() > IDLE_TIMEOUT && !s.scheduler.active() {
                break;
            }
            match self.socket.accept() {
                Ok((mut stream, peer)) => {
                    if !peer.ip().is_loopback() || s.clients.load(Ordering::Acquire) >= MAX_CLIENTS
                    {
                        continue;
                    }
                    stream.set_nonblocking(false)?;
                    stream.set_read_timeout(Some(Duration::from_secs(4)))?;
                    stream.set_write_timeout(Some(Duration::from_secs(4)))?;
                    let guard = ClientGuard(s.clone());
                    s.clients.fetch_add(1, Ordering::AcqRel);
                    let _ = thread::Builder::new()
                        .name("loopback".into())
                        .spawn(move || {
                            // Destructuring as a local guarantees the guard (and slot)
                            // is released on return, panic or thread spawn failure.
                            let _guard = guard;
                            let client = &_guard.0;
                            let reply = match request(&mut stream, client) {
                                Ok(r) => {
                                    *client.last_active.lock().unwrap() = Instant::now();
                                    route(r, client)
                                }
                                Err((status, msg)) => Reply::error(status, msg),
                            };
                            let _ = reply.send(&mut stream);
                        });
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(18))
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    s.scheduler.shutdown();
                    return Err(e);
                }
            }
        }
        // Do not tear down the program while a direct CLI is still draining.
        // A slow browser or an open folder picker gets a bounded grace period.
        s.scheduler.shutdown();
        let start = Instant::now();
        while s.scheduler.active()
            || (s.clients.load(Ordering::Acquire) > 0 && start.elapsed() < Duration::from_secs(6))
        {
            thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }
}

type Fault = (u16, &'static str);
const BAD: Fault = (400, "Неверный формат локального запроса.");
const DENIED: Fault = (403, "Доступ отклонён. Откройте окно приложения заново.");

struct Request {
    method: String,
    path: String,
    body: Vec<u8>,
}
struct Head {
    method: String,
    path: String,
    length: usize,
    end: usize,
}
fn check_headers(bytes: &[u8], s: &Session) -> Result<Option<Head>, Fault> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut h = httparse::Request::new(&mut headers);
    let offset = match h.parse(bytes).map_err(|_| BAD)? {
        httparse::Status::Complete(n) => n,
        httparse::Status::Partial => return Ok(None),
    };
    if offset > MAX_HEADER {
        return Err((431, "Слишком большие заголовки."));
    }
    let path = h.path.ok_or(BAD)?.split('?').next().ok_or(BAD)?;
    let method = h.method.ok_or(BAD)?;
    if !matches!(method, "POST" | "GET") {
        return Err((405, "Метод не поддерживается."));
    }
    let header = |name: &str| -> Result<Option<&str>, Fault> {
        let mut values = h
            .headers
            .iter()
            .filter(|v| v.name.eq_ignore_ascii_case(name));
        let v = values
            .next()
            .map(|v| std::str::from_utf8(v.value).map(str::trim))
            .transpose()
            .map_err(|_| BAD)?;
        if values.next().is_some() {
            return Err(BAD);
        }
        Ok(v)
    };
    if header("Host")? != Some(s.host.as_str())
        || header("Origin")?.is_some_and(|origin| origin != s.origin)
        || header("Sec-Fetch-Site")?.is_some_and(|v| !matches!(v, "same-origin" | "none"))
        || (path.starts_with("/api/") && header("X-Orbit-Token")? != Some(s.token.as_str()))
    {
        return Err(DENIED);
    }
    if header("Transfer-Encoding")?.is_some() || header("Expect")?.is_some() {
        return Err(BAD);
    }
    let raw_len = header("Content-Length")?.unwrap_or("0");
    if raw_len.is_empty() || !raw_len.bytes().all(|c| c.is_ascii_digit()) {
        return Err(BAD);
    }
    let length = raw_len.parse::<usize>().map_err(|_| BAD)?;
    if length > MAX_BODY {
        return Err((413, "Слишком большой запрос."));
    }
    if method == "GET" && length != 0 {
        return Err(BAD);
    }
    if method == "POST"
        && matches!(
            path,
            "/api/runs"
                | "/api/cli/check"
                | "/api/preflight"
                | "/api/project"
                | "/api/project/save"
                | "/api/project/forget"
        )
        && !header("Content-Type")?
            .and_then(|v| v.split(';').next())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
    {
        return Err((415, "Запрос принимает только JSON."));
    }
    Ok(Some(Head {
        method: method.to_owned(),
        path: path.to_owned(),
        length,
        end: offset,
    }))
}

fn request(stream: &mut TcpStream, s: &Session) -> Result<Request, Fault> {
    let mut bytes = Vec::with_capacity(4096);
    let mut block = [0u8; 4096];
    let start = Instant::now();
    let mut read = |dst: &mut Vec<u8>| -> Result<(), Fault> {
        if start.elapsed() > Duration::from_secs(8) {
            return Err((408, "Истекло время запроса."));
        }
        let n = stream.read(&mut block).map_err(|_| BAD)?;
        if n == 0 {
            return Err(BAD);
        }
        dst.extend_from_slice(&block[..n]);
        Ok(())
    };
    let head = loop {
        read(&mut bytes)?;
        if let Some(head) = check_headers(&bytes, s)? {
            break head;
        }
        if bytes.len() >= MAX_HEADER {
            return Err((431, "Слишком большие заголовки."));
        }
    };
    let end = head.end + head.length;
    while bytes.len() < end {
        read(&mut bytes)?;
    }
    if bytes.len() != end {
        return Err(BAD);
    }
    Ok(Request {
        method: head.method,
        path: head.path,
        body: bytes[head.end..].to_vec(),
    })
}

struct Reply {
    code: u16,
    mime: &'static str,
    text: String,
}
impl Reply {
    fn asset(mime: &'static str, text: impl Into<String>) -> Self {
        Self {
            code: 200,
            mime,
            text: text.into(),
        }
    }
    fn json(code: u16, value: Value) -> Self {
        Self {
            code,
            mime: "application/json",
            text: value.to_string(),
        }
    }
    fn error(code: u16, error: &str) -> Self {
        Self::json(code, json!({"error":error}))
    }
    fn send(self, stream: &mut TcpStream) -> io::Result<()> {
        let label = match self.code {
            200 => "OK",
            202 => "Accepted",
            204 => "No Content",
            400 => "Bad Request",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            408 => "Request Timeout",
            409 => "Conflict",
            413 => "Content Too Large",
            415 => "Unsupported Media Type",
            431 => "Request Header Fields Too Large",
            503 => "Service Unavailable",
            _ => "Error",
        };
        let headers=format!("HTTP/1.1 {} {}\r\nContent-Type: {}; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nContent-Security-Policy: {}\r\nX-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nCross-Origin-Resource-Policy: same-origin\r\nCross-Origin-Opener-Policy: same-origin\r\nReferrer-Policy: no-referrer\r\nPermissions-Policy: camera=(), microphone=(), geolocation=()\r\nConnection: close\r\n\r\n",self.code,label,self.mime,self.text.len(),CSP);
        stream.write_all(headers.as_bytes())?;
        stream.write_all(self.text.as_bytes())?;
        stream.flush()
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectKey {
    workspace: String,
}

fn project_state(workspace: &str, profile: Option<&Profile>) -> Value {
    let manual = ["codex", "claude"].map(|name| profile.and_then(|p| p.path_for(name)));
    json!({
        "workspace": workspace,
        "profile": profile,
        "mode": "read-only",
        "providers": providers::list(Some(workspace), manual),
    })
}

fn route(r: Request, s: &Session) -> Reply {
    match (r.method.as_str(), r.path.as_str()) {
        ("GET", "/" | "/index.html") => Reply::asset(
            "text/html",
            INDEX
                .replace("__ORBIT_TOKEN__", &s.token)
                .replace("__ORBIT_VERSION__", env!("CARGO_PKG_VERSION")),
        ),
        ("GET", "/styles.css") => Reply::asset("text/css", STYLES),
        ("GET", "/app.js") => Reply::asset("text/javascript", APPLICATION),
        ("GET", "/motion.js") => Reply::asset("text/javascript", MOTION),
        ("GET", "/favicon.ico" | "/orbit.svg") => Reply::asset("image/svg+xml", ICON),
        ("GET", "/api/providers") => {
            let last = s.profiles.last_workspace();
            Reply::json(
                200,
                json!({
                    "providers":providers::list(None, [None, None]),"version":env!("CARGO_PKG_VERSION"),
                    "default_workspace":last.as_ref().map(String::as_str).unwrap_or_default(),
                    "profiles_issue":last.err().unwrap_or_default(),
                    "can_browse":cfg!(windows),"max_agents":MAX_AGENTS,"latest":s.scheduler.latest()
                }),
            )
        }
        ("GET", "/api/history") => Reply::json(200, json!({"runs": s.scheduler.history()})),
        ("POST", "/api/cli/check") => {
            let Ok(check) = serde_json::from_slice::<providers::diagnostics::Request>(&r.body)
            else {
                return Reply::error(400, "Проверьте параметры CLI.");
            };
            let Ok(_guard) = s.launch_gate.try_lock() else {
                return Reply::error(409, "Дождитесь окончания предыдущей проверки.");
            };
            if s.scheduler.active() || s.quit.load(Ordering::Acquire) {
                return Reply::error(409, "Проверка доступна между запусками.");
            }
            match check.check(&s.profiles) {
                Ok(result) => Reply::json(200, json!(result)),
                Err((status, msg)) => Reply::error(status, msg),
            }
        }
        ("POST", "/api/project" | "/api/project/forget") => {
            let key: ProjectKey = match serde_json::from_slice(&r.body) {
                Ok(key) => key,
                Err(_) => return Reply::error(400, "Проверьте параметры папки проекта."),
            };
            let workspace = match providers::project_path(&key.workspace) {
                Ok(path) => path,
                Err(issue) => return Reply::error(400, issue),
            };
            if r.path == "/api/project/forget" {
                return match s.profiles.forget(&workspace) {
                    Ok(()) => Reply::json(200, project_state(&workspace, None)),
                    Err(issue) => Reply::error(400, issue),
                };
            }
            match s.profiles.get(&workspace) {
                Ok(profile) => Reply::json(200, project_state(&workspace, profile.as_ref())),
                Err(issue) => Reply::error(503, issue),
            }
        }
        ("POST", "/api/project/save") => {
            let profile: Profile = match serde_json::from_slice(&r.body) {
                Ok(profile) => profile,
                Err(_) => return Reply::error(400, "Проверьте формат настроек проекта."),
            };
            match s.profiles.save(profile) {
                Ok(profile) => Reply::json(200, project_state(&profile.workspace, Some(&profile))),
                Err(issue) => Reply::error(400, issue),
            }
        }
        #[cfg(windows)]
        ("POST", "/api/browse") => match crate::folder::choose() {
            Ok(path) => Reply::json(200, json!({"path":path})),
            Err(msg) => Reply::error(400, msg),
        },
        ("POST", "/api/runs" | "/api/preflight") => {
            let mut input = match serde_json::from_slice(&r.body) {
                Ok(v) => v,
                Err(_) => return Reply::error(400, "Проверьте параметры задачи."),
            };
            if r.path == "/api/preflight" {
                return match scheduler::validate_with_profiles(&mut input, Some(&s.profiles)) {
                    Ok(preflight) => Reply::json(200, json!(preflight)),
                    Err((status, msg)) => Reply::error(status, msg),
                };
            }
            let Ok(_guard) = s.launch_gate.try_lock() else {
                return Reply::error(409, "Сейчас уже идёт проверка CLI или запуск задачи.");
            };
            match s.scheduler.start_with_profiles(input, Some(&s.profiles)) {
                Ok(run) => Reply::json(202, json!(run)),
                Err((status, msg)) => Reply::error(status, msg),
            }
        }
        ("POST", "/api/quit") => {
            s.scheduler.shutdown();
            s.quit.store(true, Ordering::Release);
            Reply::json(200, json!({"ok":true}))
        }
        (verb, path) if path.starts_with("/api/runs/") => {
            let rest = &path["/api/runs/".len()..];
            let (id, cancel) = match (verb, rest.strip_suffix("/cancel")) {
                ("GET", None) => (rest, false),
                ("POST", Some(id)) => (id, true),
                _ => return Reply::error(405, "Метод не поддерживается."),
            };
            if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) {
                if let Some(run) = s.scheduler.get(id, cancel) {
                    return Reply::json(200, json!(run));
                }
            }
            Reply::error(404, "Запуск не найден или уже удалён из памяти.")
        }
        _ => Reply::error(404, "Не найдено."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_other_origins_and_require_token() {
        let server = Server::new(0).unwrap();
        let s = &server.state;
        let check = |method: &str, path: &str, headers: &str| {
            let buffer = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\n{headers}\r\n",
                s.host
            );
            check_headers(buffer.as_bytes(), s).map(|h| h.unwrap().length)
        };
        assert_eq!(check("GET", "/", ""), Ok(0));
        assert_eq!(check("GET", "/api/providers", ""), Err(DENIED));
        assert_eq!(check("POST", "/api/preflight", ""), Err(DENIED));
        assert_eq!(check("POST", "/api/cli/check", ""), Err(DENIED));
        assert_eq!(check("GET", "/api/history", ""), Err(DENIED));
        assert_eq!(
            check("GET", "/", "Origin: https://example.invalid\r\n"),
            Err(DENIED)
        );
        assert_eq!(
            check("GET", "/", "Sec-Fetch-Site: cross-site\r\n"),
            Err(DENIED)
        );
        assert!(check("GET", "/", "Host: attacker.invalid\r\n").is_err());
        assert_eq!(
            check("GET", "/", "Transfer-Encoding: chunked\r\n"),
            Err(BAD)
        );
        let auth = format!("X-Orbit-Token: {}\r\nOrigin: {}\r\n", s.token, s.origin);
        assert_eq!(check("GET", "/api/providers", &auth), Ok(0));
        assert!(check("POST", "/api/runs", &auth).is_err());
        assert_eq!(check("POST", "/api/preflight", &auth).unwrap_err().0, 415);
        assert_eq!(check("POST", "/api/cli/check", &auth).unwrap_err().0, 415);
        assert_eq!(
            check(
                "POST",
                "/api/preflight",
                &format!("{auth}Content-Type: application/json\r\nContent-Length: 42\r\n")
            ),
            Ok(42)
        );
        assert_eq!(
            check(
                "POST",
                "/api/runs",
                &format!("{auth}Content-Type: application/json\r\nContent-Length: 42\r\n")
            ),
            Ok(42)
        );
        assert_eq!(
            check(
                "POST",
                "/api/runs",
                &format!("{auth}Content-Length: 999999\r\n")
            )
            .unwrap_err()
            .0,
            413
        );
    }

    #[test]
    fn loopback_only_and_no_filesystem_routes() {
        let server = Server::new(0).unwrap();
        assert!(server.url().starts_with("http://127.0.0.1:"));
        let get = |path: &str| {
            route(
                Request {
                    method: "GET".into(),
                    path: path.into(),
                    body: vec![],
                },
                &server.state,
            )
        };
        assert!(!get("/").text.contains("__ORBIT_TOKEN__"));
        assert!(get("/").text.contains(&server.state.token));
        assert!(get("/").text.contains(env!("CARGO_PKG_VERSION")));
        assert!(!get("/").text.contains("__ORBIT_VERSION__"));
        assert_eq!(get("/../../secret").code, 404);
        assert_eq!(get("/api/runs/0").code, 404);
        assert_eq!(get("/api/quit").code, 404);
        assert!(!server.state.quit.load(Ordering::Relaxed));
    }
}
