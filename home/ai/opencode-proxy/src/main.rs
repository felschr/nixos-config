use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use hmac::{Hmac, Mac};
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::HashMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

type HmacSha256 = Hmac<Sha256>;

struct Config {
    host: String,
    port: u16,
    opencode: String,
    nono: String,
    default_dir: PathBuf,
    allowed: Vec<PathBuf>,
    password: String,
    version: String,
    url: String,
    database: PathBuf,
    registration: PathBuf,
}

struct Backend {
    port: u16,
    // Held so the backend process lives as long as the proxy.
    _child: Child,
}

struct State {
    config: Arc<Config>,
    backends: Mutex<HashMap<PathBuf, Backend>>,
    next_port: AtomicU16,
}

fn required(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("missing {name}"))
}

fn home() -> PathBuf {
    PathBuf::from(env::var("HOME").unwrap_or_else(|_| "/home/felschr".into()))
}

fn env_path(name: &str, fallback: PathBuf) -> PathBuf {
    env::var_os(name).map(PathBuf::from).unwrap_or(fallback)
}

fn basic(secret: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("opencode:{secret}")))
}

fn session_token_valid(token: &str, password: &str) -> bool {
    (|| -> Option<bool> {
        let (expires, signature) = token.split_once('.')?;
        if !expires.bytes().all(|byte| byte.is_ascii_digit()) {
            return Some(false);
        }
        let expiry: u64 = expires.parse().ok()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs();
        if expiry <= now {
            return Some(false);
        }
        let mut key_mac = HmacSha256::new_from_slice(password.as_bytes()).ok()?;
        key_mac.update(b"opencode-session-v1");
        let key = key_mac.finalize().into_bytes();
        let mut mac = HmacSha256::new_from_slice(&key).ok()?;
        mac.update(expires.as_bytes());
        let expected = mac.finalize().into_bytes();
        let actual = URL_SAFE_NO_PAD.decode(signature).ok()?;
        Some(expected.as_slice() == actual.as_slice())
    })()
    .unwrap_or(false)
}

fn authorized(headers: &[Header], password: &str) -> bool {
    for header in headers {
        if !header.field.as_str().as_str().eq_ignore_ascii_case("authorization") {
            continue;
        }
        let value = header.value.as_str();
        let Some(encoded) = value.strip_prefix("Basic ") else {
            return false;
        };
        let Ok(decoded) = STANDARD.decode(encoded) else {
            return false;
        };
        let Ok(text) = String::from_utf8(decoded) else {
            return false;
        };
        let Some((username, secret)) = text.split_once(':') else {
            return false;
        };
        return username == "opencode"
            && (secret == password || session_token_valid(secret, password));
    }
    false
}

fn read_password(config_file: &Path) -> String {
    let text = fs::read_to_string(config_file).expect("cannot read opencode service config");
    let value: Value = serde_json::from_str(&text).expect("invalid opencode service config");
    value["password"]
        .as_str()
        .expect("missing service password")
        .to_owned()
}

fn read_version(opencode: &str) -> String {
    let output = Command::new(opencode)
        .arg("--version")
        .output()
        .expect("cannot read opencode version");
    let text = String::from_utf8_lossy(&output.stdout);
    text.split_whitespace()
        .last()
        .expect("empty opencode version")
        .trim_start_matches('v')
        .to_owned()
}

fn random_id() -> String {
    let mut bytes = [0u8; 16];
    if let Ok(mut file) = fs::File::open("/dev/urandom") {
        let _ = file.read_exact(&mut bytes);
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn register(config: &Config) {
    let info = json!({
        "id": random_id(),
        "version": config.version,
        "url": config.url,
        "pid": std::process::id(),
        "password": config.password,
    });
    if let Some(parent) = config.registration.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&config.registration)
        .expect("cannot write service registration");
    let _ = file.write_all(info.to_string().as_bytes());
}

fn allowed_directory(config: &Config, value: &str) -> Option<PathBuf> {
    let path = fs::canonicalize(value).ok()?;
    config
        .allowed
        .iter()
        .any(|root| path == *root || path.starts_with(root))
        .then_some(path)
}

fn session_directory(config: &Config, session_id: &str) -> Option<String> {
    let connection = Connection::open_with_flags(
        &config.database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    connection
        .query_row(
            "select directory from session_v2 where id = ?1 and time_archived is null",
            [session_id],
            |row| row.get(0),
        )
        .ok()
}

fn backend_port(state: &Arc<State>, directory: &Path) -> Result<u16, String> {
    if let Some(backend) = state.backends.lock().unwrap().get(directory) {
        return Ok(backend.port);
    }
    let config = &state.config;
    let port = state.next_port.fetch_add(1, Ordering::SeqCst);
    let child = Command::new(&config.nono)
        .args([
            "run",
            "--allow-cwd",
            "--allow-file",
            "/dev/ptmx",
            "--profile",
            "nolabs-ai/opencode",
            "--",
            &config.opencode,
            "serve",
            "--hostname",
            "127.0.0.1",
            "--port",
            &port.to_string(),
        ])
        .current_dir(directory)
        .env("OPENCODE_PASSWORD", &config.password)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot start backend: {error}"))?;
    state
        .backends
        .lock()
        .unwrap()
        .insert(directory.to_path_buf(), Backend { port, _child: child });
    for _ in 0..200 {
        let url = format!("http://127.0.0.1:{port}/api/info");
        if let Ok(response) = ureq::get(&url)
            .set("Authorization", &basic(&config.password))
            .call()
        {
            if response.status() == 200 {
                return Ok(port);
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(format!("backend for {} did not start", directory.display()))
}

fn forward(
    method: &str,
    port: u16,
    path: &str,
    headers: &[Header],
    body: &[u8],
) -> Result<ureq::Response, ureq::Error> {
    let url = format!("http://127.0.0.1:{port}{path}");
    let mut request = ureq::request(method, &url);
    for header in headers {
        let name = header.field.as_str().as_str();
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host" | "content-length" | "connection" | "accept-encoding"
        ) {
            continue;
        }
        request = request.set(name, header.value.as_str());
    }
    if body.is_empty() {
        request.call()
    } else {
        request.send_bytes(body)
    }
}

fn respond_json(request: Request, status: u16, value: Value) {
    let body = value.to_string();
    let mut response = Response::from_string(body).with_status_code(StatusCode(status));
    response.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
    let _ = request.respond(response);
}

fn respond_stream(request: Request, response: ureq::Response, method: &str) {
    let status = response.status();
    let status_text = response.status_text().to_owned();
    let length = response
        .header("content-length")
        .and_then(|value| value.parse::<usize>().ok());
    let no_body = method == "HEAD" || (100..200).contains(&status) || status == 204 || status == 304;
    let mut out = request.into_writer();
    let _ = write!(out, "HTTP/1.1 {status} {status_text}\r\n");
    for name in response.headers_names() {
        let lower = name.to_ascii_lowercase();
        if matches!(lower.as_str(), "connection" | "transfer-encoding")
            || (no_body && lower == "content-length")
        {
            continue;
        }
        if let Some(value) = response.header(&name) {
            let _ = write!(out, "{name}: {value}\r\n");
        }
    }
    if !no_body && length.is_none() {
        let _ = write!(out, "Transfer-Encoding: chunked\r\n");
    }
    let _ = write!(out, "Connection: close\r\n\r\n");
    let _ = out.flush();
    if no_body {
        return;
    }

    let mut reader = response.into_reader();
    let mut buffer = [0u8; 4096];
    loop {
        let Ok(count) = reader.read(&mut buffer) else {
            break;
        };
        if count == 0 {
            break;
        }
        if length.is_none() {
            let _ = write!(out, "{count:x}\r\n");
        }
        let _ = out.write_all(&buffer[..count]);
        if length.is_none() {
            let _ = write!(out, "\r\n");
        }
        let _ = out.flush();
    }
    if length.is_none() {
        let _ = write!(out, "0\r\n\r\n");
        let _ = out.flush();
    }
}

enum Up {
    /// A backend's `server.connected` frame, held back so the client sees one.
    Connected(u16, String),
    Bytes(Vec<u8>),
}

/// One client's multiplexed `/api/event` connection: which backend carries
/// which stream ID, and the channel feeding the downstream writer.
struct EventFan {
    streams: Mutex<HashMap<u16, String>>,
    sender: mpsc::Sender<Up>,
}

/// A client's visible stream ID points at its fan, so space subscriptions can
/// be fanned out to every backend with that backend's own stream ID.
fn event_clients() -> &'static Mutex<HashMap<String, Arc<EventFan>>> {
    static CLIENTS: OnceLock<Mutex<HashMap<String, Arc<EventFan>>>> = OnceLock::new();
    CLIENTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Extracts the stream ID from the first `server.connected` frame in `buffer`,
/// with the offset just past the frame's blank-line end.
fn first_stream_frame(buffer: &[u8]) -> Option<(String, usize)> {
    let marker = buffer.windows(16).position(|window| window == b"server.connected")?;
    let mut end = marker;
    loop {
        if end + 1 >= buffer.len() {
            return None;
        }
        end += 1;
        if buffer[end] == b'\n' && buffer[end - 1] == b'\n' {
            end += 1;
            break;
        }
    }
    let needle = b"\"stream\":\"";
    let start = buffer[..end]
        .windows(10)
        .position(|window| window == needle)?
        + 10;
    let stop = buffer[start..end].iter().position(|byte| *byte == b'"')? + start;
    Some((String::from_utf8_lossy(&buffer[start..stop]).into_owned(), end))
}

fn write_chunk(out: &mut dyn Write, data: &[u8]) -> bool {
    if data.is_empty() {
        return true;
    }
    (|| -> std::io::Result<()> {
        write!(out, "{:x}\r\n", data.len())?;
        out.write_all(data)?;
        out.write_all(b"\r\n")?;
        out.flush()
    })()
    .is_ok()
}

/// Streams every backend's `/api/event` into one downstream connection and
/// synthesizes a single `server.connected` from the first backend to answer.
fn respond_events(request: Request, state: Arc<State>, path: &str) {
    let ports: Vec<u16> = {
        let backends = state.backends.lock().unwrap();
        backends.values().map(|backend| backend.port).collect()
    };
    if ports.is_empty() {
        respond_json(request, 503, json!({ "error": "no backends running" }));
        return;
    }
    let (sender, receiver) = mpsc::channel::<Up>();
    let fan = Arc::new(EventFan {
        streams: Mutex::new(HashMap::new()),
        sender,
    });
    for port in ports {
        let fan = fan.clone();
        let config = state.config.clone();
        let path = path.to_owned();
        thread::spawn(move || read_events(port, &config, &path, fan));
    }

    let mut out = request.into_writer();
    let _ = write!(
        out,
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\ntransfer-encoding: chunked\r\nconnection: close\r\n\r\n"
    );
    let _ = out.flush();

    let mut visible: Option<String> = None;
    for message in receiver {
        match message {
            Up::Connected(port, stream) => {
                fan.streams
                    .lock()
                    .unwrap()
                    .insert(port, stream.clone());
                if visible.is_none() {
                    visible = Some(stream.clone());
                    event_clients()
                        .lock()
                        .unwrap()
                        .insert(stream.clone(), fan.clone());
                    let created = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|duration| duration.as_millis())
                        .unwrap_or(0);
                    let frame = format!(
                        "data: {{\"id\":\"{}\",\"created\":{},\"type\":\"server.connected\",\"data\":{{\"stream\":\"{}\"}}}}\n\n",
                        random_id(),
                        created,
                        stream
                    );
                    if !write_chunk(&mut out, frame.as_bytes()) {
                        break;
                    }
                }
            }
            Up::Bytes(data) => {
                if !write_chunk(&mut out, &data) {
                    break;
                }
            }
        }
    }
    if let Some(stream) = visible {
        event_clients().lock().unwrap().remove(&stream);
    }
}

/// One upstream `/api/event` reader. The backend's own `server.connected`
/// frame is reported through the channel instead of forwarded.
fn read_events(port: u16, config: &Config, path: &str, fan: Arc<EventFan>) {
    let url = format!("http://127.0.0.1:{port}{path}");
    let Ok(response) = ureq::get(&url)
        .set("Authorization", &basic(&config.password))
        .set("Accept", "text/event-stream")
        .call()
    else {
        return;
    };
    if response.status() != 200 {
        return;
    }
    let mut reader = response.into_reader();
    let mut buffer = [0u8; 4096];
    let mut pending: Vec<u8> = Vec::new();
    let mut sniffing = true;
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(_) => break,
        };
        if sniffing {
            pending.extend_from_slice(&buffer[..count]);
            match first_stream_frame(&pending) {
                Some((stream, end)) => {
                    sniffing = false;
                    let _ = fan.sender.send(Up::Connected(port, stream));
                    let rest = pending.split_off(end);
                    if !rest.is_empty() {
                        let _ = fan.sender.send(Up::Bytes(rest));
                    }
                    pending.clear();
                }
                None if pending.len() > 64 * 1024 => {
                    sniffing = false;
                    let _ = fan.sender.send(Up::Bytes(std::mem::take(&mut pending)));
                }
                None => {}
            }
            continue;
        }
        if fan.sender.send(Up::Bytes(buffer[..count].to_vec())).is_err() {
            break;
        }
    }
}

/// Fans a space subscription out to every backend the client's stream covers,
/// because each backend only delivers to streams opened on itself.
fn fan_space(request: Request, config: &Config, path: &str, body: &[u8]) {
    let value = serde_json::from_slice::<Value>(body).unwrap_or(json!({}));
    let Some(stream) = value["stream"].as_str().map(|value| value.to_owned()) else {
        respond_json(request, 400, json!({ "error": "missing stream" }));
        return;
    };
    let Some(fan) = event_clients().lock().unwrap().get(&stream).cloned() else {
        respond_json(request, 400, json!({ "error": "unknown stream" }));
        return;
    };
    let targets: Vec<(u16, String)> = fan
        .streams
        .lock()
        .unwrap()
        .iter()
        .map(|(port, stream)| (*port, stream.clone()))
        .collect();
    let mut delivered = false;
    for (port, upstream) in targets {
        let url = format!("http://127.0.0.1:{port}{path}");
        let payload = json!({ "stream": upstream, "spaces": value["spaces"] });
        if let Ok(response) = ureq::post(&url)
            .set("Authorization", &basic(&config.password))
            .set("Content-Type", "application/json")
            .send_string(&payload.to_string())
        {
            if response.status() < 300 {
                delivered = true;
            }
        }
    }
    if delivered {
        respond_empty(request, 204);
    } else {
        respond_json(request, 400, json!({ "error": "no backend accepted the subscription" }));
    }
}

fn respond_empty(request: Request, status: u16) {
    let _ = request.respond(Response::empty(StatusCode(status)));
}

fn method_name(method: &Method) -> &'static str {
    match method {
        Method::Get => "GET",
        Method::Post => "POST",
        Method::Put => "PUT",
        Method::Patch => "PATCH",
        Method::Delete => "DELETE",
        Method::Head => "HEAD",
        Method::Options => "OPTIONS",
        _ => "GET",
    }
}

fn handle(mut request: Request, state: Arc<State>) {
    let config = &state.config;
    let method = method_name(request.method()).to_owned();
    let path = request.url().to_owned();
    let mut body = Vec::new();
    let _ = request.as_reader().read_to_end(&mut body);
    let headers = request.headers().to_vec();

    if !path.starts_with("/auth/connect/") && !authorized(&headers, &config.password) {
        respond_json(request, 401, json!({ "error": "unauthorized" }));
        return;
    }

    let clean_path = path.split('?').next().unwrap_or(&path);
    if clean_path == "/api/event" && method == "GET" {
        respond_events(request, state, &path);
        return;
    }
    if clean_path == "/api/experimental/space/subscribe"
        || clean_path == "/api/experimental/space/unsubscribe"
    {
        fan_space(request, config, clean_path, &body);
        return;
    }
    if clean_path == "/api/info" {
        respond_json(
            request,
            200,
            json!({
                "version": config.version,
                "pid": std::process::id(),
                "urls": [config.url],
                "hostname": config.host,
                "paths": { "tmp": "/tmp/opencode" },
                "capabilities": {},
            }),
        );
        return;
    }

    let result = (|| -> Result<ureq::Response, String> {
        let mut directory = config.default_dir.clone();
        if clean_path == "/api/session" && method == "POST" {
            if let Ok(value) = serde_json::from_slice::<Value>(&body) {
                if let Some(value) = value["location"]["directory"].as_str() {
                    directory = allowed_directory(config, value)
                        .ok_or_else(|| format!("workspace is not allowed: {value}"))?;
                }
            }
        } else if let Some(rest) = clean_path.strip_prefix("/api/session/") {
            let session_id = rest.split('/').next().unwrap_or("");
            if let Some(value) = session_directory(config, session_id) {
                directory = allowed_directory(config, &value)
                    .ok_or_else(|| format!("workspace is not allowed: {value}"))?;
            } else {
                directory = allowed_directory(config, &config.default_dir.to_string_lossy())
                    .unwrap_or_else(|| config.default_dir.clone());
            }
        } else {
            let query_header = headers.iter().find(|header| {
                header
                    .field
                    .as_str()
                    .as_str()
                    .eq_ignore_ascii_case("x-opencode-directory")
            });
            if let Some(header) = query_header {
                let decoded = percent_decode(header.value.as_str());
                directory = allowed_directory(config, &decoded)
                    .ok_or_else(|| format!("workspace is not allowed: {decoded}"))?;
            } else if let Some(query) = path.split_once('?').map(|(_, query)| query) {
                for pair in query.split('&') {
                    let value = pair
                        .strip_prefix("location%5Bdirectory%5D=")
                        .or_else(|| pair.strip_prefix("location[directory]="));
                    if let Some(value) = value {
                        let decoded = percent_decode(value);
                        directory = allowed_directory(config, &decoded)
                            .ok_or_else(|| format!("workspace is not allowed: {decoded}"))?;
                    }
                }
            }
        }
        let port = backend_port(&state, &directory)?;
        forward(&method, port, &path, &headers, &body)
            .map_err(|error| format!("backend request failed: {error}"))
    })();

    match result {
        Ok(response) => respond_stream(request, response, &method),
        Err(error) => respond_json(request, 400, json!({ "error": error })),
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (
                (bytes[index + 1] as char).to_digit(16),
                (bytes[index + 2] as char).to_digit(16),
            ) {
                output.push((high * 16 + low) as u8);
                index += 3;
                continue;
            }
        }
        output.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn main() {
    let host = required("OPENCODE_PROXY_HOST");
    let port: u16 = env::var("OPENCODE_PROXY_PORT")
        .unwrap_or_else(|_| "49374".into())
        .parse()
        .expect("bad port");
    let config_file = env_path(
        "OPENCODE_PROXY_CONFIG",
        home().join(".config/opencode/service.json"),
    );
    let state_home = env_path("XDG_STATE_HOME", home().join(".local/state"));
    let data_home = env_path("XDG_DATA_HOME", home().join(".local/share"));
    let default_dir = fs::canonicalize(required("OPENCODE_PROXY_DEFAULT_DIR"))
        .expect("default workspace does not exist");
    let allowed = required("OPENCODE_PROXY_ALLOW")
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| fs::canonicalize(line).ok())
        .collect::<Vec<_>>();
    let password = read_password(&config_file);
    let version = read_version(&required("OPENCODE_PROXY_OPENCODE"));
    let config = Arc::new(Config {
        url: format!("http://{host}:{port}"),
        host,
        port,
        opencode: required("OPENCODE_PROXY_OPENCODE"),
        nono: required("OPENCODE_PROXY_NONO"),
        default_dir,
        allowed,
        password,
        version,
        database: data_home.join("opencode/opencode.db"),
        registration: state_home.join("opencode/service.json"),
    });
    register(&config);
    let state = Arc::new(State {
        config: config.clone(),
        backends: Mutex::new(HashMap::new()),
        next_port: AtomicU16::new(49400),
    });
    if let Err(error) = backend_port(&state, &config.default_dir) {
        panic!("default backend did not start: {error}");
    }
    let address: SocketAddr = format!("{}:{}", config.host, config.port)
        .parse()
        .expect("bad listen address");
    let server = Arc::new(Server::http(address).expect("cannot bind proxy"));
    loop {
        match server.recv() {
            Ok(request) => {
                let state = state.clone();
                thread::spawn(move || handle(request, state));
            }
            Err(error) => eprintln!("opencode-proxy: {error}"),
        }
    }
}
