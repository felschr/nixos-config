use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use bytes::Bytes;
use hmac::{Hmac, Mac};
use http_body::Frame;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::Incoming;
use hyper::header::{HeaderMap, HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use notify::{recommended_watcher, RecursiveMode, Watcher};
use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::{HashMap, HashSet, VecDeque};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::mpsc as async_mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::StreamExt;

type Body = BoxBody<Bytes, io::Error>;
type HmacSha256 = Hmac<Sha256>;

fn full_body(bytes: Vec<u8>) -> Body {
    Full::new(Bytes::from(bytes))
        .map_err(|never| match never {})
        .boxed()
}

fn empty_body() -> Body {
    full_body(Vec::new())
}

fn stream_body(receiver: async_mpsc::Receiver<Result<Bytes, io::Error>>) -> Body {
    StreamBody::new(ReceiverStream::new(receiver).map(|item| item.map(Frame::data))).boxed()
}

/// Bridges the sync response writers to hyper's streaming bodies. Used from
/// `spawn_blocking`, hence `blocking_send`.
struct ChannelWriter(async_mpsc::Sender<Result<Bytes, io::Error>>);

impl Write for ChannelWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0
            .blocking_send(Ok(Bytes::copy_from_slice(data)))
            .map_err(|_| io::Error::new(ErrorKind::BrokenPipe, "stream closed"))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn body_channel() -> (ChannelWriter, async_mpsc::Receiver<Result<Bytes, io::Error>>) {
    let (sender, receiver) = async_mpsc::channel(16);
    (ChannelWriter(sender), receiver)
}

struct StreamOutcome {
    status: u16,
    headers: Vec<(String, String)>,
    receiver: async_mpsc::Receiver<Result<Bytes, io::Error>>,
}

enum Outcome {
    Response(Response<Body>),
    Stream(StreamOutcome),
    Upgrade {
        headers: Vec<(HeaderName, HeaderValue)>,
        upstream: TcpStream,
    },
}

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
    service_id: String,
}

struct Backend {
    port: u16,
    // Held so the backend process lives as long as the proxy.
    child: Child,
}

struct State {
    config: Arc<Config>,
    backends: Mutex<HashMap<PathBuf, Backend>>,
    spawning: Mutex<HashSet<PathBuf>>,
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

fn authorized(headers: &HeaderMap, password: &str) -> bool {
    let Some(value) = headers.get("authorization") else {
        return false;
    };
    let Ok(value) = value.to_str() else {
        return false;
    };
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
    username == "opencode" && (secret == password || session_token_valid(secret, password))
}

fn read_password(config_file: &Path) -> String {
    let text = fs::read_to_string(config_file).unwrap_or_default();
    let mut value: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({}));
    if let Some(password) = value["password"].as_str() {
        return password.to_owned();
    }
    // Hosts without an older OpenCode install have no service config yet.
    // Sandboxed agents read this file, so keep it JSON with a 0600 mode.
    let password = format!("{}{}", random_id(), random_id());
    value["password"] = json!(password);
    write_json_file(config_file, &value);
    password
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

fn stream_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::builder()
            .timeout_connect(Duration::from_secs(5))
            .timeout_read(Duration::from_secs(60))
            .build()
    })
}

fn request_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::builder()
            .timeout_connect(Duration::from_secs(5))
            .timeout(Duration::from_secs(30))
            .build()
    })
}

/// Profiles are registry-managed, so a fresh host has no `nolabs-ai/opencode`
/// profile yet. Pull it lazily instead of requiring a manual step per host.
fn ensure_nono_profile(config: &Config) -> Result<(), String> {
    let output = Command::new(&config.nono)
        .args(["profile", "list"])
        .output()
        .map_err(|error| format!("cannot list nono profiles: {error}"))?;
    if String::from_utf8_lossy(&output.stdout).contains("nolabs-ai/opencode") {
        return Ok(());
    }
    let status = Command::new(&config.nono)
        .args(["pull", "nolabs-ai/opencode", "--silent"])
        .status()
        .map_err(|error| format!("cannot pull nono profile: {error}"))?;
    if !status.success() {
        return Err("cannot pull nono profile nolabs-ai/opencode".into());
    }
    Ok(())
}

/// A registered `opencode serve --service` from an earlier session would keep
/// capturing clients after this proxy restarts. Stop it before taking over the
/// registration, but only while its command line still identifies it.
fn is_stray_service(pid: i32) -> bool {
    let path = format!("/proc/{pid}/cmdline");
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let command = String::from_utf8_lossy(&bytes).replace('\0', " ");
    command.contains("opencode") && command.contains("serve") && command.contains("--service")
}

fn evict_stray(config: &Config) {
    let Ok(text) = fs::read_to_string(&config.registration) else {
        return;
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    let Some(pid) = value["pid"].as_i64() else {
        return;
    };
    let pid = pid as i32;
    if pid <= 0 || pid == std::process::id() as i32 || !is_stray_service(pid) {
        return;
    }
    eprintln!("opencode-proxy: stopping stray service {pid}");
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    for _ in 0..20 {
        if !is_stray_service(pid) {
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
    if is_stray_service(pid) {
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
}

fn write_json_file(path: &Path, info: &Value) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temporary = path.with_file_name(format!("{name}.tmp-{}", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)
        .expect("cannot write service registration");
    let _ = file.write_all(info.to_string().as_bytes());
    let _ = file.sync_all();
    drop(file);
    fs::rename(temporary, path).expect("cannot install service registration");
}

fn registration_info(config: &Config) -> Value {
    json!({
        "id": config.service_id,
        "version": config.version,
        "url": config.url,
        "pid": std::process::id(),
        "password": config.password,
    })
}

/// Keep the CLI registration pointing at this proxy. A stray `serve --service`
/// can otherwise overwrite it and capture subsequent launches.
fn register(config: &Config) {
    write_json_file(&config.registration, &registration_info(config));
}

fn registration_current(config: &Config) -> bool {
    let expected = registration_info(config);
    fs::read_to_string(&config.registration)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .as_ref()
        == Some(&expected)
}

/// Watch the registration's directory, not the file: registration writes use
/// rename, which replaces the inode a file watch would be bound to.
fn watch_registration(config: Arc<Config>) {
    let Some(directory) = config.registration.parent() else {
        return;
    };
    let watcher_config = config.clone();
    let mut watcher = match recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok() && !registration_current(&watcher_config) {
            register(&watcher_config);
        }
    }) {
        Ok(watcher) => watcher,
        Err(error) => {
            eprintln!("opencode-proxy: cannot watch service registration: {error}");
            return;
        }
    };
    if let Err(error) = watcher.watch(directory, RecursiveMode::NonRecursive) {
        eprintln!("opencode-proxy: cannot watch {}: {error}", directory.display());
        return;
    }
    if !registration_current(&config) {
        register(&config);
    }
    thread::spawn(move || {
        let _watcher = watcher;
        loop {
            thread::park();
        }
    });
}

fn allowed_directory(config: &Config, value: &str) -> Option<PathBuf> {
    let path = fs::canonicalize(value).ok()?;
    config
        .allowed
        .iter()
        .any(|root| path == *root || path.starts_with(root))
        .then_some(path)
}

/// Mobile clients use the home directory as an unscoped location for global
/// endpoints such as /api/form. Serve those from the default backend instead
/// of rejecting a path that is intentionally outside the workspace list.
fn location_directory(config: &Config, value: &str) -> Result<PathBuf, String> {
    let home = fs::canonicalize(home()).unwrap_or_else(|_| home());
    if fs::canonicalize(value).ok().as_deref() == Some(home.as_path()) {
        return Ok(config.default_dir.clone());
    }
    allowed_directory(config, value).ok_or_else(|| format!("workspace is not allowed: {value}"))
}

fn read_connection(config: &Config) -> Result<Connection, String> {
    let connection = Connection::open_with_flags(
        &config.database,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| format!("cannot open database: {error}"))?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| format!("cannot set busy timeout: {error}"))?;
    Ok(connection)
}

fn write_connection(config: &Config) -> Result<Connection, String> {
    let connection = Connection::open_with_flags(
        &config.database,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| format!("cannot open database: {error}"))?;
    connection
        .busy_timeout(Duration::from_secs(5))
        .map_err(|error| format!("cannot set busy timeout: {error}"))?;
    Ok(connection)
}

fn session_directory(config: &Config, session_id: &str) -> Result<Option<String>, String> {
    let connection = read_connection(config)?;
    match connection.query_row(
        // Archived sessions still need their own workspace: the mobile app
        // and TUI load diff/log before they can restore one.
        "select directory from session_v2 where id = ?1",
        [session_id],
        |row| row.get(0),
    ) {
        Ok(directory) => Ok(Some(directory)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(error) => Err(format!("cannot read session directory: {error}")),
    }
}

fn allowed_session_directory(config: &Config, id: &str) -> Result<Option<PathBuf>, String> {
    match session_directory(config, id)? {
        Some(value) => allowed_directory(config, &value)
            .map(Some)
            .ok_or_else(|| format!("workspace is not allowed: {value}")),
        None => Ok(None),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn automation_directory(config: &Config, id: &str) -> Result<Option<String>, String> {
    let connection = read_connection(config)?;
    match connection.query_row(
        "select directory from automation where id = ?1",
        [id],
        |row| row.get(0),
    ) {
        Ok(directory) => Ok(Some(directory)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(error) => Err(format!("cannot read automation directory: {error}")),
    }
}

/// Path segments are percent-encoded by the API client, and the backend
/// decodes them before matching. Decode here too or the DB lookup misses and
/// the request silently falls through to the default backend.
fn automation_id_from_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/api/experimental/automation/")?;
    let id = rest.split('/').next().unwrap_or("");
    (!id.is_empty()).then(|| percent_decode(id))
}

/// Hold OpenCode's own leader lease so its servers stay followers. Without
/// this, whichever server claims the lease would run every workspace's
/// automations inside its own nono sandbox.
fn claim_leadership(config: &Config, owner: &str, force: bool) -> Result<bool, String> {
    let connection = write_connection(config)?;
    let now = now_ms();
    let value = json!({ "owner": owner, "until": now + 60_000 }).to_string();
    let changed = if force {
        connection.execute(
            "insert into kv (key, value, time_created, time_updated)
             values ('automation:leader', ?1, ?2, ?2)
             on conflict(key) do update set value = excluded.value,
             time_updated = excluded.time_updated",
            params![value, now],
        )
    } else {
        connection.execute(
            "insert into kv (key, value, time_created, time_updated)
             values ('automation:leader', ?1, ?2, ?2)
             on conflict(key) do update set value = excluded.value,
             time_updated = excluded.time_updated
             where json_extract(kv.value, '$.owner') = ?3
                or json_extract(kv.value, '$.until') <= ?2",
            params![value, now, owner],
        )
    }
    .map_err(|error| format!("cannot claim automation lease: {error}"))?;
    Ok(changed > 0)
}

/// Event automations are excluded: OpenCode only watches them from its leader
/// loop, which the proxy displaces. They have no `next_due_at`, so polling
/// cannot fire them and pause/resume would only cancel their watch.
fn due_automations(config: &Config) -> Result<Vec<(String, String, String)>, String> {
    let connection = read_connection(config)?;
    let mut statement = connection
        .prepare(
            "select id, directory, json_extract(trigger, '$.type') from automation
             where status = 'active'
               and json_extract(trigger, '$.type') != 'event'
               and ((next_due_at is not null and next_due_at <= ?1)
                    or (retry_at is not null and retry_at <= ?1))
             order by next_due_at",
        )
        .map_err(|error| format!("cannot query automations: {error}"))?;
    let rows = statement
        .query_map([now_ms()], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(|error| format!("cannot read automations: {error}"))?;
    let mut due = Vec::new();
    for row in rows {
        match row {
            Ok(row) => due.push(row),
            Err(error) => eprintln!("opencode-proxy: automation row: {error}"),
        }
    }
    Ok(due)
}

/// Mirror OpenCode's non-forced completion for `at`: the forced run leaves the
/// row active with a past due time, so without this it would refire forever.
fn complete_one_off(config: &Config, id: &str) -> Result<(), String> {
    let connection = write_connection(config)?;
    connection
        .execute(
            "update automation set status = 'done', next_due_at = NULL, time_updated = ?2
             where id = ?1 and status = 'active' and json_extract(trigger, '$.type') = 'at'",
            params![id, now_ms()],
        )
        .map_err(|error| format!("cannot complete automation {id}: {error}"))?;
    Ok(())
}

/// OpenCode's own tick skips disabled projects, but the proxy is the leader,
/// so it has to apply the same `automations: false` kill switch. Documents are
/// ordered from built-in to project config, so the last explicit value wins.
fn automations_enabled(config: &Config, port: u16) -> bool {
    let url = format!("http://127.0.0.1:{port}/api/config");
    let response = match request_agent()
        .get(&url)
        .set("Authorization", &basic(&config.password))
        .call()
    {
        Ok(response) => response,
        Err(error) => {
            eprintln!("opencode-proxy: cannot read config for automation check: {error}");
            return true;
        }
    };
    let documents: Value = match serde_json::from_reader(response.into_reader()) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("opencode-proxy: cannot parse config for automation check: {error}");
            return true;
        }
    };
    config_automations_enabled(&documents)
}

fn config_automations_enabled(documents: &Value) -> bool {
    let Some(documents) = documents.as_array() else {
        return true;
    };
    let mut enabled = true;
    for document in documents {
        if let Some(value) = document["info"]["automations"].as_bool() {
            enabled = value;
        }
    }
    enabled
}

/// Mirror OpenCode's tick: a disabled row keeps its schedule but backs off for
/// an hour instead of being reconsidered every polling cycle.
fn mark_disabled(config: &Config, id: &str) -> Result<(), String> {
    let connection = write_connection(config)?;
    let now = now_ms();
    connection
        .execute(
            "update automation set last_outcome = 'disabled', retry_at = ?2,
             time_updated = ?3 where id = ?1 and status = 'active'",
            params![id, now + 3_600_000, now],
        )
        .map_err(|error| format!("cannot disable automation {id}: {error}"))?;
    Ok(())
}

/// `resume` advances the slot and clears `retry_at` before `run`, and `run`
/// does not set it on failure. Restore a near-term retry so a failed daily
/// cron is not lost until tomorrow.
fn record_run_failure(config: &Config, id: &str) -> Result<(), String> {
    let connection = write_connection(config)?;
    connection
        .execute(
            "update automation set retry_at = ?2, time_updated = ?2
             where id = ?1 and status = 'active' and json_extract(trigger, '$.type') != 'at'",
            params![id, now_ms() + 300_000],
        )
        .map_err(|error| format!("cannot retry automation {id}: {error}"))?;
    Ok(())
}

/// Shell and code actions block for the whole run; prompt actions return
/// after admitting the prompt, while the model turn continues in the session.
fn automation_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::builder()
            .timeout_connect(Duration::from_secs(5))
            .timeout(Duration::from_secs(600))
            .build()
    })
}

/// Post one automation action and return its response body. ureq turns 4xx/5xx
/// into `Err`, so a successful `Ok` already means the action was accepted.
fn post_automation_action(
    config: &Config,
    port: u16,
    id: &str,
    action: &str,
) -> Result<String, String> {
    let url = format!("http://127.0.0.1:{port}/api/experimental/automation/{id}/{action}");
    let response = automation_agent()
        .post(&url)
        .set("Authorization", &basic(&config.password))
        .send(std::io::empty())
        .map_err(|error| format!("HTTP {action}: {error}"))?;
    let status = response.status();
    let mut body = String::new();
    let _ = response.into_reader().read_to_string(&mut body);
    if status >= 300 {
        return Err(format!("HTTP {action}: {status}"));
    }
    Ok(body)
}

/// `run` returns the updated automation row, wrapped in `data`.
fn automation_info(body: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(body).ok()?;
    Some(value.get("data").cloned().unwrap_or(value))
}

fn drop_backend(state: &Arc<State>, directory: &Path) {
    let mut backends = state.backends.lock().unwrap();
    if let Some(mut backend) = backends.remove(directory) {
        let _ = backend.child.kill();
        let _ = backend.child.wait();
    }
}

/// Fire one due automation in the backend whose sandbox covers its directory.
/// `resume` recomputes the next slot with OpenCode's own cron/TZ logic, and
/// `run` fires once without changing the schedule.
fn fire_automation(state: Arc<State>, id: String, directory: String, trigger: String) {
    let config = &state.config;
    let Some(root) = allowed_directory(config, &directory) else {
        eprintln!("opencode-proxy: automation {id}: workspace {directory} is not allowed");
        return;
    };
    let port = match backend_port(&state, &root) {
        Ok(port) => port,
        Err(error) => {
            eprintln!("opencode-proxy: automation {id}: {error}");
            return;
        }
    };
    if !automations_enabled(config, port) {
        if let Err(error) = mark_disabled(config, &id) {
            eprintln!("opencode-proxy: {error}");
        }
        return;
    }
    let mut paused = false;
    let mut failed = false;
    let mut run_body = String::new();
    for action in ["pause", "resume", "run"] {
        match post_automation_action(config, port, &id, action) {
            Ok(body) => {
                if action == "pause" {
                    paused = true;
                }
                if action == "run" {
                    run_body = body;
                }
            }
            Err(error) => {
                eprintln!("opencode-proxy: automation {id} {action}: {error}");
                if action == "pause" {
                    drop_backend(&state, &root);
                }
                failed = true;
                break;
            }
        }
    }
    if failed {
        if paused {
            for attempt in 0..3 {
                if post_automation_action(config, port, &id, "resume").is_ok() {
                    paused = false;
                    break;
                }
                if attempt < 2 {
                    thread::sleep(Duration::from_millis(500));
                }
            }
            if paused {
                eprintln!("opencode-proxy: automation {id} left paused; resume it manually");
            }
        }
        return;
    }
    let info = automation_info(&run_body);
    let status = info.as_ref().and_then(|value| value["status"].as_str());
    let outcome = info
        .as_ref()
        .and_then(|value| value["lastOutcome"].as_str());
    if status == Some("paused") {
        eprintln!("opencode-proxy: automation {id} was paused during its run; left as-is");
    } else if outcome == Some("failed") {
        if let Err(error) = record_run_failure(config, &id) {
            eprintln!("opencode-proxy: {error}");
        }
    } else if trigger == "at" {
        if let Err(error) = complete_one_off(config, &id) {
            eprintln!("opencode-proxy: {error}");
        }
    }
}

/// Dispatch only while holding OpenCode's leader lease. Without the lease a
/// backend ticks every workspace's automations inside its own sandbox.
fn scheduler(state: Arc<State>, owner: String, mut leader: bool) {
    // A failed startup claim must still be able to displace a live leader;
    // once claimed, renewals are conditional so two proxies cannot both lead.
    let mut claimed_once = leader;
    let mut last_claim = Instant::now();
    let mut last_success = if leader {
        Instant::now()
    } else {
        Instant::now() - Duration::from_secs(60)
    };
    let mut attempts: HashMap<String, Instant> = HashMap::new();
    let inflight = Arc::new(Mutex::new(HashSet::new()));
    loop {
        if last_claim.elapsed() >= Duration::from_secs(20) {
            last_claim = Instant::now();
            match claim_leadership(&state.config, &owner, !claimed_once) {
                Ok(true) => {
                    claimed_once = true;
                    leader = true;
                    last_success = Instant::now();
                }
                Ok(false) => leader = false,
                Err(error) => eprintln!("opencode-proxy: {error}"),
            }
        }
        if leader && last_success.elapsed() < Duration::from_secs(60) {
            attempts.retain(|_, time| time.elapsed() < Duration::from_secs(60));
            match due_automations(&state.config) {
                Ok(due) => {
                    for (id, directory, trigger) in due {
                        let busy = inflight.lock().unwrap().contains(&id);
                        if attempts.contains_key(&id) || busy {
                            continue;
                        }
                        attempts.insert(id.clone(), Instant::now());
                        inflight.lock().unwrap().insert(id.clone());
                        let state = state.clone();
                        let inflight = inflight.clone();
                        thread::spawn(move || {
                            fire_automation(state, id.clone(), directory, trigger);
                            inflight.lock().unwrap().remove(&id);
                        });
                    }
                }
                Err(error) => eprintln!("opencode-proxy: {error}"),
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// Return the backend for `directory`, spawning at most one per directory.
/// The scheduler fires several automations in parallel, so check-then-spawn
/// must be atomic to avoid leaking a second server process.
fn backend_port(state: &Arc<State>, directory: &Path) -> Result<u16, String> {
    loop {
        if let Some(port) = state
            .backends
            .lock()
            .unwrap()
            .get(directory)
            .map(|b| b.port)
        {
            return Ok(port);
        }
        {
            let mut spawning = state.spawning.lock().unwrap();
            if spawning.contains(directory) {
                drop(spawning);
                thread::sleep(Duration::from_millis(100));
                continue;
            }
            spawning.insert(directory.to_path_buf());
        }
        break;
    }
    let result = spawn_backend(state, directory);
    state.spawning.lock().unwrap().remove(directory);
    result
}

fn spawn_backend(state: &Arc<State>, directory: &Path) -> Result<u16, String> {
    let config = state.config.clone();
    ensure_nono_profile(&config)?;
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
        .insert(directory.to_path_buf(), Backend { port, child });
    for _ in 0..200 {
        let url = format!("http://127.0.0.1:{port}/api/info");
        if let Ok(response) = request_agent()
            .get(&url)
            .set("Authorization", &basic(&config.password))
            .call()
        {
            if response.status() == 200 {
                notify_backend(port);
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
    headers: &HeaderMap,
    body: &[u8],
) -> Result<ureq::Response, ureq::Error> {
    let url = format!("http://127.0.0.1:{port}{path}");
    let mut request = ureq::request(method, &url);
    for (name, value) in headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host" | "content-length" | "connection" | "accept-encoding" | "transfer-encoding"
        ) {
            continue;
        }
        let Ok(value) = value.to_str() else {
            continue;
        };
        request = request.set(name.as_str(), value);
    }
    // An uncompressed reply keeps its Content-Length; Hex 3.4.0's raw HTTP
    // client cannot decode chunked bodies.
    request = request.set("Accept-Encoding", "identity");
    if body.is_empty() {
        request.call()
    } else {
        request.send_bytes(body)
    }
}

fn json_response(status: u16, value: Value) -> Response<Body> {
    let mut response = Response::new(full_body(value.to_string().into_bytes()));
    *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    response
        .headers_mut()
        .insert("content-type", HeaderValue::from_static("application/json"));
    response
}

fn empty_response(status: u16) -> Response<Body> {
    let mut response = Response::new(empty_body());
    *response.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    response
}

/// Forwards a backend response as a buffered hyper body. Hyper sets
/// Content-Length from a full body, so raw clients never see chunk framing.
/// Event streams and WebSocket upgrades are handled before this path.
fn buffered_response(response: ureq::Response, method: &str) -> Outcome {
    let status = response.status();
    let no_body = method == "HEAD" || (100..200).contains(&status) || status == 204 || status == 304;
    let mut headers = Vec::new();
    for name in response.headers_names() {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "connection" | "transfer-encoding" | "content-length" | "content-encoding"
        ) {
            continue;
        }
        if let Some(value) = response.header(&name) {
            headers.push((name, value.to_owned()));
        }
    }
    let mut bytes = Vec::new();
    if !no_body {
        if let Err(error) = response.into_reader().read_to_end(&mut bytes) {
            return Outcome::Response(json_response(
                502,
                json!({ "error": format!("backend read failed: {error}") }),
            ));
        }
    }
    let length = bytes.len();
    let mut out = Response::new(full_body(bytes));
    *out.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    if !no_body {
        out.headers_mut()
            .insert("content-length", HeaderValue::from(length as u64));
    }
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            out.headers_mut().insert(name, value);
        }
    }
    Outcome::Response(out)
}

const EVENT_QUEUE: usize = 1024;
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
const SEEN_LIMIT: usize = 4096;

enum Up {
    /// A backend's `server.connected` frame, held back so the client sees one.
    Connected(u16, String),
    Bytes(Vec<u8>),
    /// An upstream stream ended; the client must reconnect to get a fresh view.
    Eof(u16),
}

/// Bounded history of already-forwarded space events, so catch-up replayed by
/// two backends sharing the DB is delivered to the client only once.
struct Seen {
    keys: HashSet<String>,
    order: VecDeque<String>,
}

impl Seen {
    fn new() -> Self {
        Self {
            keys: HashSet::new(),
            order: VecDeque::new(),
        }
    }

    fn insert(&mut self, key: String) -> bool {
        if !self.keys.insert(key.clone()) {
            return false;
        }
        self.order.push_back(key.clone());
        if self.order.len() > SEEN_LIMIT {
            if let Some(old) = self.order.pop_front() {
                self.keys.remove(&old);
            }
        }
        true
    }
}

/// One client's multiplexed `/api/event` connection: which backend carries
/// which stream ID, and the bounded channel feeding the downstream writer.
struct EventFan {
    id: String,
    path: String,
    config: Arc<Config>,
    streams: Mutex<HashMap<u16, String>>,
    ports: Mutex<HashSet<u16>>,
    sender: mpsc::SyncSender<Up>,
    seen: Mutex<Seen>,
    /// Last space subscription, replayed to backends that appear later.
    subscription: Mutex<Option<(String, Value)>>,
    alive: AtomicBool,
}

/// A client's visible stream ID points at its fan, so space subscriptions can
/// be fanned out to every backend with that backend's own stream ID.
fn event_clients() -> &'static Mutex<HashMap<String, Arc<EventFan>>> {
    static CLIENTS: OnceLock<Mutex<HashMap<String, Arc<EventFan>>>> = OnceLock::new();
    CLIENTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn live_fans() -> &'static Mutex<HashMap<String, Arc<EventFan>>> {
    static FANS: OnceLock<Mutex<HashMap<String, Arc<EventFan>>>> = OnceLock::new();
    FANS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Drop the whole client when its queue is full or the downstream is gone.
fn send(fan: &EventFan, message: Up) -> bool {
    match fan.sender.try_send(message) {
        Ok(()) => true,
        Err(_) => {
            fan.alive.store(false, Ordering::Relaxed);
            false
        }
    }
}

impl EventFan {
    /// Start one reader per backend, including backends created after this
    /// client opened its event stream.
    fn track(self: &Arc<Self>, port: u16) {
        if !self.ports.lock().unwrap().insert(port) {
            return;
        }
        let fan = self.clone();
        let config = self.config.clone();
        let path = self.path.clone();
        thread::spawn(move || read_events(port, &config, &path, fan));
    }
}

/// Include a backend created after clients opened their streams.
fn notify_backend(port: u16) {
    let fans: Vec<Arc<EventFan>> = live_fans().lock().unwrap().values().cloned().collect();
    for fan in fans {
        fan.track(port);
    }
}

/// Split `pending` into complete SSE frames; a frame ends at a blank line and
/// is forwarded with its terminator intact.
fn take_frames(pending: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    loop {
        let end = pending.iter().enumerate().find_map(|(index, byte)| {
            if *byte != b'\n' || index == 0 {
                return None;
            }
            if pending[index - 1] == b'\n' {
                Some(index + 1)
            } else if index >= 3
                && pending[index - 1] == b'\r'
                && pending[index - 2] == b'\n'
                && pending[index - 3] == b'\r'
            {
                Some(index + 1)
            } else {
                None
            }
        });
        let Some(end) = end else {
            break;
        };
        frames.push(pending.drain(..end).collect());
    }
    frames
}

/// Decode a frame's `data:` lines as JSON. SSE comments have no data line and
/// are therefore not treated as events.
fn frame_json(frame: &[u8]) -> Option<Value> {
    let mut data = Vec::new();
    for line in frame.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if let Some(rest) = line.strip_prefix(b"data:") {
            let rest = rest.strip_prefix(b" ").unwrap_or(rest);
            if !data.is_empty() {
                data.push(b'\n');
            }
            data.extend_from_slice(rest);
        }
    }
    if data.is_empty() {
        return None;
    }
    serde_json::from_slice(&data).ok()
}

/// Space events replayed by several backends share the same DB, so identify
/// them by space and revision before forwarding.
fn space_key(value: &Value) -> Option<String> {
    let event = value["type"].as_str()?;
    if !event.starts_with("experimental.space.") {
        return None;
    }
    let space = value["data"]["space"].as_str()?;
    Some(match event {
        "experimental.space.updated" | "experimental.space.deleted" => {
            format!("{event}:{space}:{}", value["data"]["revision"])
        }
        _ => format!("{event}:{space}"),
    })
}

/// Deliver one subscription to every stream currently known to a fan. Callers
/// hold `streams` so registration and subscription cannot race.
fn deliver_locked(
    streams: &HashMap<u16, String>,
    path: &str,
    spaces: &Value,
    password: &str,
) -> bool {
    let mut delivered = 0;
    for (port, upstream) in streams {
        let payload = json!({ "stream": upstream, "spaces": spaces });
        let url = format!("http://127.0.0.1:{port}{path}");
        if let Ok(response) = request_agent()
            .post(&url)
            .set("Authorization", &basic(password))
            .set("Content-Type", "application/json")
            .send_string(&payload.to_string())
        {
            if response.status() < 300 {
                delivered += 1;
            }
        }
    }
    delivered == streams.len()
}

fn write_chunk(out: &mut dyn Write, data: &[u8]) -> bool {
    if data.is_empty() {
        return true;
    }
    out.write_all(data).is_ok()
}

/// Streams every backend's `/api/event` into one downstream connection and
/// synthesizes a single `server.connected` from the first backend to answer.
fn respond_events(state: Arc<State>, path: &str) -> Outcome {
    let config = state.config.clone();
    let ports: Vec<u16> = {
        let backends = state.backends.lock().unwrap();
        backends.values().map(|backend| backend.port).collect()
    };
    if ports.is_empty() {
        return Outcome::Response(json_response(503, json!({ "error": "no backends running" })));
    }
    let (out, receiver) = body_channel();
    let (sender, fan_receiver) = mpsc::sync_channel(EVENT_QUEUE);
    let fan = Arc::new(EventFan {
        id: random_id(),
        path: path.to_owned(),
        config: config.clone(),
        streams: Mutex::new(HashMap::new()),
        ports: Mutex::new(HashSet::new()),
        sender,
        seen: Mutex::new(Seen::new()),
        subscription: Mutex::new(None),
        alive: AtomicBool::new(true),
    });
    live_fans()
        .lock()
        .unwrap()
        .insert(fan.id.clone(), fan.clone());
    for port in ports {
        fan.track(port);
    }

    // The pump must run in a separate blocking task: sending into a full body
    // channel would otherwise deadlock the `spawn_blocking` task that is
    // waiting to hand this response to hyper.
    tokio::task::spawn_blocking(move || pump_events(fan, fan_receiver, out, state));
    Outcome::Stream(StreamOutcome {
        status: 200,
        headers: vec![
            ("content-type".into(), "text/event-stream".into()),
            ("cache-control".into(), "no-cache".into()),
        ],
        receiver,
    })
}

fn pump_events(
    fan: Arc<EventFan>,
    fan_receiver: mpsc::Receiver<Up>,
    mut out: ChannelWriter,
    state: Arc<State>,
) {
    let mut visible: Option<String> = None;
    let started = Instant::now();
    loop {
        let message = match fan_receiver.recv_timeout(Duration::from_secs(1)) {
            Ok(message) => message,
            Err(RecvTimeoutError::Timeout) => {
                if !fan.alive.load(Ordering::Relaxed)
                    || (visible.is_none() && started.elapsed() >= FIRST_FRAME_TIMEOUT)
                {
                    break;
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        match message {
            Up::Connected(port, stream) => {
                {
                    let mut streams = fan.streams.lock().unwrap();
                    streams.insert(port, stream.clone());
                    let subscription = fan.subscription.lock().unwrap().clone();
                    if let Some((path, spaces)) = subscription {
                        deliver_locked(&streams, &path, &spaces, &fan.config.password);
                    }
                }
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
                        "data: {{\"id\":\"evt_{}\",\"created\":{},\"type\":\"server.connected\",\"data\":{{\"stream\":\"{}\"}}}}\n\n",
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
            Up::Eof(port) => {
                fan.streams.lock().unwrap().remove(&port);
                // Drop the dead backend so the next request spawns a fresh one
                // instead of handing every reconnecting client a broken stream.
                let mut backends = state.backends.lock().unwrap();
                let directories: Vec<PathBuf> = backends
                    .iter()
                    .filter(|(_, backend)| backend.port == port)
                    .map(|(directory, _)| directory.clone())
                    .collect();
                for directory in directories {
                    if let Some(mut backend) = backends.remove(&directory) {
                        let _ = backend.child.kill();
                    }
                }
                break;
            }
        }
    }
    live_fans().lock().unwrap().remove(&fan.id);
    if let Some(stream) = visible {
        event_clients().lock().unwrap().remove(&stream);
    }
}

/// One upstream `/api/event` reader. The backend's own `server.connected`
/// frame is reported through the channel instead of forwarded.
fn read_events(port: u16, config: &Config, path: &str, fan: Arc<EventFan>) {
    let url = format!("http://127.0.0.1:{port}{path}");
    let Ok(response) = stream_agent()
        .get(&url)
        .set("Authorization", &basic(&config.password))
        .set("Accept", "text/event-stream")
        .call()
    else {
        send(&fan, Up::Eof(port));
        return;
    };
    if response.status() != 200 {
        send(&fan, Up::Eof(port));
        return;
    }
    let mut reader = response.into_reader();
    let mut buffer = [0u8; 4096];
    let mut pending: Vec<u8> = Vec::new();
    let mut sniffing = true;
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => count,
        };
        pending.extend_from_slice(&buffer[..count]);
        for frame in take_frames(&mut pending) {
            if sniffing {
                let stream = frame_json(&frame)
                    .and_then(|value| value["data"]["stream"].as_str().map(str::to_owned));
                match stream {
                    Some(stream) => {
                        sniffing = false;
                        if !send(&fan, Up::Connected(port, stream)) {
                            return;
                        }
                    }
                    // SSE keepalive comments carry no JSON; wait for the real
                    // first frame. Anything else has no usable stream ID.
                    None if frame.first() == Some(&b':') => {}
                    None => {
                        send(&fan, Up::Eof(port));
                        return;
                    }
                }
                continue;
            }
            if let Some(value) = frame_json(&frame) {
                if let Some(key) = space_key(&value) {
                    if !fan.seen.lock().unwrap().insert(key) {
                        continue;
                    }
                }
            }
            if !send(&fan, Up::Bytes(frame)) {
                return;
            }
        }
        if pending.len() > 1024 * 1024 {
            break;
        }
    }
    send(&fan, Up::Eof(port));
}

/// Fans a space subscription out to every backend the client's stream covers,
/// and remembers it so backends created later receive it too.
fn fan_space(config: &Config, path: &str, body: &[u8]) -> Outcome {
    let value = serde_json::from_slice::<Value>(body).unwrap_or(json!({}));
    let Some(stream) = value["stream"].as_str().map(|value| value.to_owned()) else {
        return Outcome::Response(json_response(400, json!({ "error": "missing stream" })));
    };
    let Some(fan) = event_clients().lock().unwrap().get(&stream).cloned() else {
        return Outcome::Response(json_response(400, json!({ "error": "unknown stream" })));
    };
    let spaces = value["spaces"].clone();
    let delivered = {
        let streams = fan.streams.lock().unwrap();
        *fan.subscription.lock().unwrap() = Some((path.to_owned(), spaces.clone()));
        deliver_locked(&streams, path, &spaces, &config.password)
    };
    if delivered {
        Outcome::Response(empty_response(204))
    } else {
        Outcome::Response(json_response(
            400,
            json!({ "error": "not all backends accepted the subscription" }),
        ))
    }
}

/// Runs the synchronous routing/forwarding work in `spawn_blocking`. The
/// request body and headers are already collected by the hyper service.
fn process(method: String, path: String, headers: HeaderMap, body: Vec<u8>, state: Arc<State>) -> Outcome {
    let config = &state.config;
    if !path.starts_with("/auth/connect/") && !authorized(&headers, &config.password) {
        return Outcome::Response(json_response(401, json!({ "error": "unauthorized" })));
    }

    let clean_path = path.split('?').next().unwrap_or(&path);
    if clean_path == "/api/event" && method == "GET" {
        return respond_events(state, &path);
    }
    if clean_path == "/api/experimental/space/subscribe"
        || clean_path == "/api/experimental/space/unsubscribe"
    {
        return fan_space(config, clean_path, &body);
    }
    if clean_path == "/api/info" {
        return Outcome::Response(json_response(
            200,
            json!({
                "version": config.version,
                "pid": std::process::id(),
                "urls": [config.url],
                "hostname": config.host,
                "paths": { "tmp": "/tmp/opencode" },
                "capabilities": {},
            }),
        ));
    }

    let upgrade = headers
        .get("upgrade")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("websocket"));
    let port = match route(&state, &method, &path, &body, &headers) {
        Ok(port) => port,
        Err(error) => match error.strip_prefix("__404__") {
            Some(message) => {
                return Outcome::Response(json_response(404, json!({ "error": message })));
            }
            None => {
                return Outcome::Response(json_response(400, json!({ "error": error })));
            }
        },
    };
    if upgrade {
        return relay_upgrade(port, &method, &path, &headers);
    }
    match forward(&method, port, &path, &headers, &body) {
        Ok(response) => buffered_response(response, &method),
        // Keep the backend's own status and error body: clients can then show
        // the real failure instead of a generic proxy error.
        Err(ureq::Error::Status(_, response)) => buffered_response(response, &method),
        Err(error) => Outcome::Response(json_response(
            502,
            json!({ "error": format!("backend request failed: {error}") }),
        )),
    }
}

/// Resolves the backend port for a request, without forwarding it. Callers
/// forward themselves, so upgrade requests can bypass the HTTP client.
fn route(
    state: &Arc<State>,
    method: &str,
    path: &str,
    body: &[u8],
    headers: &HeaderMap,
) -> Result<u16, String> {
    let config = &*state.config;
    let clean_path = path.split('?').next().unwrap_or(path);
    let mut directory = config.default_dir.clone();
    if clean_path == "/api/session" && method == "POST" {
        if let Ok(value) = serde_json::from_slice::<Value>(&body) {
            if let Some(value) = value["location"]["directory"].as_str() {
                directory = location_directory(config, value)?;
            }
        }
    } else if clean_path == "/api/experimental/automation" && method == "POST" {
        if let Ok(value) = serde_json::from_slice::<Value>(&body) {
            // OpenCode resolves `session.location.directory` before the
            // body's `directory`; reject conflicts instead of routing to
            // a sandbox that cannot read the session's project.
            let session_dir = match value["sessionID"].as_str() {
                Some(id) => allowed_session_directory(config, id)?,
                None => None,
            };
            let body_dir = value["directory"]
                .as_str()
                .map(|value| {
                    allowed_directory(config, value)
                        .ok_or_else(|| format!("workspace is not allowed: {value}"))
                })
                .transpose()?;
            directory = match (session_dir, body_dir) {
                (Some(session), Some(body)) if session != body => {
                    return Err(format!(
                        "session directory {} conflicts with body directory {}",
                        session.display(),
                        body.display()
                    ));
                }
                (Some(session), _) => session,
                (None, Some(body)) => body,
                (None, None) => config.default_dir.clone(),
            };
            // The runner's sandbox is chosen from `automation.directory`,
            // so a prompt targeting a session elsewhere would execute
            // outside that sandbox.
            if let Some(target) = value["action"]["to"]["session"].as_str() {
                let target_dir = allowed_session_directory(config, target)?
                    .ok_or_else(|| format!("unknown target session: {target}"))?;
                if target_dir != directory {
                    return Err(format!(
                        "target session directory {} differs from automation directory {}",
                        target_dir.display(),
                        directory.display()
                    ));
                }
            }
        }
    } else if clean_path == "/api/experimental/automation" && method == "GET" {
        if let Some(query) = path.split_once('?').map(|(_, query)| query) {
            for pair in query.split('&') {
                if let Some(value) = pair.strip_prefix("directory=") {
                    let decoded = percent_decode(value);
                    directory = allowed_directory(config, &decoded)
                        .ok_or_else(|| format!("workspace is not allowed: {decoded}"))?;
                } else if let Some(value) = pair.strip_prefix("sessionID=") {
                    if let Some(value) = allowed_session_directory(config, &percent_decode(value))?
                    {
                        directory = value;
                    }
                }
            }
        }
    } else if let Some(id) = automation_id_from_path(clean_path) {
        let value = automation_directory(config, &id)?
            .ok_or_else(|| format!("__404__no such automation: {id}"))?;
        directory = allowed_directory(config, &value)
            .ok_or_else(|| format!("workspace is not allowed: {value}"))?;
    } else if let Some(rest) = clean_path.strip_prefix("/api/session/") {
        let session_id = percent_decode(rest.split('/').next().unwrap_or(""));
        if let Some(value) = allowed_session_directory(config, &session_id)? {
            directory = value;
        } else {
            directory = allowed_directory(config, &config.default_dir.to_string_lossy())
                .unwrap_or_else(|| config.default_dir.clone());
        }
    } else {
        let query_header = headers.get("x-opencode-directory");
        if let Some(header) = query_header.and_then(|value| value.to_str().ok()) {
            let decoded = percent_decode(header);
            directory = location_directory(config, &decoded)?;
        } else if let Some(query) = path.split_once('?').map(|(_, query)| query) {
            for pair in query.split('&') {
                let value = pair
                    .strip_prefix("location%5Bdirectory%5D=")
                    .or_else(|| pair.strip_prefix("location[directory]="));
                if let Some(value) = value {
                    let decoded = percent_decode(value);
                    directory = location_directory(config, &decoded)?;
                }
            }
        }
    }
    let port = backend_port(state, &directory)?;
    Ok(port)
}

/// Negotiates a WebSocket upgrade against the backend over a fresh TCP
/// connection. The backend's 101 headers are returned with the outcome; the
/// hyper service sends them and then pipes the upgraded client socket to this
/// backend socket in both directions. ureq cannot carry `Upgrade`, so this
/// bypasses `forward`.
fn relay_upgrade(port: u16, method: &str, path: &str, headers: &HeaderMap) -> Outcome {
    let mut upstream = match TcpStream::connect(("127.0.0.1", port)) {
        Ok(stream) => stream,
        Err(error) => {
            return Outcome::Response(json_response(
                502,
                json!({ "error": format!("backend connect failed: {error}") }),
            ));
        }
    };
    upstream.set_nodelay(true).ok();
    let mut raw = Vec::new();
    let _ = write!(raw, "{method} {path} HTTP/1.1\r\n");
    let mut host = false;
    for (name, value) in headers.iter() {
        if name.as_str().eq_ignore_ascii_case("host") {
            host = true;
            continue;
        }
        let Ok(value) = value.to_str() else {
            continue;
        };
        let _ = write!(raw, "{}: {}\r\n", name.as_str(), value);
    }
    if !host {
        let _ = write!(raw, "Host: 127.0.0.1:{port}\r\n");
    }
    let _ = write!(raw, "\r\n");
    if upstream
        .write_all(&raw)
        .and_then(|_| upstream.flush())
        .is_err()
    {
        return Outcome::Response(json_response(
            502,
            json!({ "error": "backend request failed" }),
        ));
    }

    // Read the backend's response head before either socket is handed over.
    upstream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        match upstream.read(&mut byte) {
            Ok(0) | Err(_) => {
                return Outcome::Response(json_response(
                    502,
                    json!({ "error": "backend upgrade failed" }),
                ));
            }
            Ok(_) => {
                head.push(byte[0]);
                if head.ends_with(b"\r\n\r\n") {
                    break;
                }
                if head.len() > 16384 {
                    return Outcome::Response(json_response(
                        502,
                        json!({ "error": "backend upgrade response too large" }),
                    ));
                }
            }
        }
    }
    upstream.set_read_timeout(None).ok();
    upstream.set_nonblocking(true).ok();
    let text = String::from_utf8_lossy(&head);
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(0);
    if status != 101 {
        return Outcome::Response(json_response(
            502,
            json!({ "error": format!("backend upgrade refused: {status}") }),
        ));
    }

    let mut response_headers = Vec::new();
    for line in text.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "connection" | "upgrade" | "transfer-encoding" | "content-length"
        ) {
            continue;
        }
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value.trim()),
        ) {
            response_headers.push((name, value));
        }
    }
    Outcome::Upgrade {
        headers: response_headers,
        upstream,
    }
}

/// Pipes an upgraded client connection to the backend until either side ends.
async fn pipe_upgrade(client: hyper::upgrade::Upgraded, upstream: TcpStream) {
    let Ok(upstream) = tokio::net::TcpStream::from_std(upstream) else {
        return;
    };
    let (mut client_read, mut client_write) = tokio::io::split(TokioIo::new(client));
    let (mut backend_read, mut backend_write) = tokio::io::split(upstream);
    let _ = tokio::join!(
        tokio::io::copy(&mut client_read, &mut backend_write),
        tokio::io::copy(&mut backend_read, &mut client_write),
    );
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;
    use std::io::BufRead;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn relay_upgrade_negotiates_and_pipes_both_ways() {
        // A fake backend: answers the upgrade with 101 and echoes bytes back.
        let backend_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let backend_port = backend_listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (socket, _) = backend_listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(socket.try_clone().expect("clone"));
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "GET /api/experimental/client-mcp HTTP/1.1");
            loop {
                line.clear();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let mut writer = socket;
            writer
                .write_all(
                    b"HTTP/1.1 101 Switching Protocols\r\n\
                      Upgrade: websocket\r\n\
                      Sec-WebSocket-Accept: fakeaccept\r\n\r\n",
                )
                .unwrap();
            let mut buffer = [0u8; 64];
            while let Ok(count) = writer.read(&mut buffer) {
                if count == 0 {
                    break;
                }
                let mut reply = b"echo:".to_vec();
                reply.extend_from_slice(&buffer[..count]);
                if writer.write_all(&reply).is_err() {
                    break;
                }
            }
        });

        // A hyper server that relays upgrades to the fake backend.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server_port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let service = service_fn(move |mut request: Request<Incoming>| {
                    let upgrade = hyper::upgrade::on(&mut request);
                    let (parts, _) = request.into_parts();
                    let path = parts.uri.to_string();
                    let outcome = relay_upgrade(backend_port, "GET", &path, &parts.headers);
                    async move {
                        let Outcome::Upgrade { headers, upstream } = outcome else {
                            return Ok::<Response<Body>, Infallible>(json_response(
                                502,
                                json!({ "error": "upgrade failed" }),
                            ));
                        };
                        tokio::spawn(async move {
                            if let Ok(client) = upgrade.await {
                                pipe_upgrade(client, upstream).await;
                            }
                        });
                        let mut response = Response::new(empty_body());
                        *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
                        response.headers_mut().insert(
                            "connection",
                            HeaderValue::from_static("Upgrade"),
                        );
                        response
                            .headers_mut()
                            .insert("upgrade", HeaderValue::from_static("websocket"));
                        for (name, value) in headers {
                            response.headers_mut().insert(name, value);
                        }
                        Ok(response)
                    }
                });
                tokio::spawn(async move {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .with_upgrades()
                        .await;
                });
            }
        });

        // The client: raw upgrade request, then the handshake and payload.
        let mut client = tokio::net::TcpStream::connect(("127.0.0.1", server_port))
            .await
            .unwrap();
        client
            .write_all(
                b"GET /api/experimental/client-mcp HTTP/1.1\r\n\
                  Host: localhost\r\n\
                  Upgrade: websocket\r\n\
                  Connection: Upgrade\r\n\
                  Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                  Sec-WebSocket-Version: 13\r\n\r\n",
            )
            .await
            .unwrap();

        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            client.read_exact(&mut byte).await.unwrap();
            head.push(byte[0]);
            if head.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let head = String::from_utf8_lossy(&head);
        assert!(head.starts_with("HTTP/1.1 101 "), "head: {head}");
        assert!(head.to_ascii_lowercase().contains("sec-websocket-accept"));

        client.write_all(b"ping").await.unwrap();
        let mut reply = [0u8; 8];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"echo:pin");
    }

    #[tokio::test]
    async fn events_stream_returns_before_the_body_is_drained() {
        // A backend that emits far more frames than the body channel holds:
        // the pump must not block the task that hands the response to hyper.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let _ = socket.read(&mut buffer);
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n\
                      data: {\"type\":\"server.connected\",\"data\":{\"stream\":\"s\"}}\r\n\r\n",
                )
                .unwrap();
            for _ in 0..40 {
                let _ = socket.write_all(
                    b"data: {\"type\":\"session.updated\",\"data\":{\"stream\":\"s\"}}\r\n\r\n",
                );
            }
            thread::sleep(Duration::from_millis(200));
        });

        let config = Arc::new(Config {
            host: "127.0.0.1".into(),
            port: 49374,
            opencode: "opencode".into(),
            nono: "nono".into(),
            default_dir: PathBuf::from("/etc/nixos"),
            allowed: vec![PathBuf::from("/etc/nixos")],
            password: "pw".into(),
            version: "2.4.6".into(),
            url: "http://127.0.0.1:49374".into(),
            database: PathBuf::from("/tmp/opencode/test.db"),
            registration: PathBuf::from("/tmp/opencode/service.json"),
            service_id: "test".into(),
        });
        let child = Command::new("sleep").arg("30").spawn().unwrap();
        let state = Arc::new(State {
            config,
            backends: Mutex::new(HashMap::from([(
                PathBuf::from("/etc/nixos"),
                Backend { port, child },
            )])),
            spawning: Mutex::new(HashSet::new()),
            next_port: AtomicU16::new(49400),
        });
        let outcome = tokio::time::timeout(
            Duration::from_secs(3),
            tokio::task::spawn_blocking(move || respond_events(state, "/api/event")),
        )
        .await
        .expect("event stream setup blocked")
        .unwrap();
        assert!(matches!(outcome, Outcome::Stream(_)));
    }

    #[test]
    fn forwarded_responses_are_buffered_with_content_length() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let backend = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let count = socket.read(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..count]);
            }
            let request = String::from_utf8_lossy(&request).to_ascii_lowercase();
            assert!(request.contains("accept-encoding: identity"), "{request}");
            let body = b"{\"data\":[]}";
            write!(
                socket,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ntransfer-encoding: chunked\r\n\r\n{:x}\r\n",
                body.len()
            )
            .unwrap();
            socket.write_all(body).unwrap();
            socket.write_all(b"\r\n0\r\n\r\n").unwrap();
        });
        let response = forward("GET", port, "/api/session", &HeaderMap::new(), &[]).unwrap();
        backend.join().unwrap();
        let Outcome::Response(response) = buffered_response(response, "GET") else {
            panic!("forwarded response should be buffered");
        };
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-length"], "11");
        assert!(response.headers().get("transfer-encoding").is_none());
    }

    #[tokio::test]
    async fn backend_errors_keep_their_status_and_body() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let backend = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 4096];
            let _ = socket.read(&mut buffer);
            socket
                .write_all(
                    b"HTTP/1.1 500 Internal Server Error\r\ncontent-type: application/json\r\ncontent-length: 18\r\n\r\n{\"message\":\"boom\"}",
                )
                .unwrap();
        });
        let error = forward("GET", port, "/api/session", &HeaderMap::new(), &[]).unwrap_err();
        let ureq::Error::Status(_, response) = error else {
            panic!("expected a backend status error");
        };
        backend.join().unwrap();
        let Outcome::Response(response) = buffered_response(response, "GET") else {
            panic!("backend error should be buffered");
        };
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"{\"message\":\"boom\"}");
    }

    #[test]
    fn splits_frames_and_keeps_terminators() {
        let mut pending = b"data: first\n\ndata: second\r\n\r\n: keepalive\n\n".to_vec();
        let frames = take_frames(&mut pending);
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].as_slice(), b"data: first\n\n");
        assert_eq!(frames[1].as_slice(), b"data: second\r\n\r\n");
        assert!(pending.is_empty());
    }

    #[test]
    fn decodes_data_and_ignores_comments() {
        let frame = b"data: {\"type\":\"server.connected\",\"data\":{\"stream\":\"s\"}}\n\n";
        assert_eq!(frame_json(frame).unwrap()["data"]["stream"], "s");
        assert!(frame_json(b": keepalive\n\n").is_none());
    }

    #[test]
    fn space_events_are_keyed_by_revision() {
        let value: Value = serde_json::from_str(
            r#"{"type":"experimental.space.updated","data":{"space":"notes","revision":3}}"#,
        )
        .unwrap();
        assert_eq!(
            space_key(&value).unwrap(),
            "experimental.space.updated:notes:3"
        );
        let other: Value =
            serde_json::from_str(r#"{"type":"session.updated","data":{"space":"notes"}}"#).unwrap();
        assert!(space_key(&other).is_none());
    }

    #[test]
    fn automation_paths_are_routed_by_id() {
        assert_eq!(
            automation_id_from_path("/api/experimental/automation/aut_123/run").as_deref(),
            Some("aut_123")
        );
        assert_eq!(
            automation_id_from_path("/api/experimental/automation/aut_123").as_deref(),
            Some("aut_123")
        );
        assert_eq!(
            automation_id_from_path("/api/experimental/automation/%61ut_123").as_deref(),
            Some("aut_123")
        );
        assert_eq!(
            automation_id_from_path("/api/experimental/automation"),
            None
        );
    }

    #[test]
    fn config_automations_honors_last_explicit_value() {
        assert!(config_automations_enabled(&json!([])));
        assert!(config_automations_enabled(
            &json!([{"info":{"automations":false}},{"info":{"automations":true}}])
        ));
        assert!(!config_automations_enabled(
            &json!([{"info":{"automations":true}},{"info":{"automations":false}}])
        ));
        assert!(config_automations_enabled(
            &json!({"info":{"automations":false}})
        ));
    }

    #[test]
    fn automation_info_reads_wrapped_and_plain_responses() {
        let info =
            automation_info(r#"{"data":{"status":"active","lastOutcome":"failed"}}"#).unwrap();
        assert_eq!(info["status"].as_str(), Some("active"));
        assert_eq!(info["lastOutcome"].as_str(), Some("failed"));
        let info = automation_info(r#"{"status":"paused"}"#).unwrap();
        assert_eq!(info["status"].as_str(), Some("paused"));
        assert!(automation_info("not json").is_none());
    }

    #[test]
    fn seen_is_bounded_and_deduplicates() {
        let mut seen = Seen::new();
        assert!(seen.insert("a".into()));
        assert!(!seen.insert("a".into()));
        for index in 0..SEEN_LIMIT + 10 {
            seen.insert(index.to_string());
        }
        assert!(seen.keys.len() <= SEEN_LIMIT);
    }
}

#[tokio::main]
async fn main() {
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
    let allowed = required("OPENCODE_PROXY_ALLOW")
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter_map(|line| fs::canonicalize(line).ok())
        .collect::<Vec<_>>();
    let default_dir = env::var_os("OPENCODE_PROXY_DEFAULT_DIR")
        .map(PathBuf::from)
        .and_then(|path| fs::canonicalize(path).ok())
        .or_else(|| allowed.first().cloned());
    let Some(default_dir) = default_dir else {
        panic!("no usable workspace: OPENCODE_PROXY_DEFAULT_DIR is missing and OPENCODE_PROXY_ALLOW has no existing directory");
    };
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
        service_id: random_id(),
    });
    evict_stray(&config);
    register(&config);
    watch_registration(config.clone());
    // Claim before any backend starts, otherwise the first one can tick other
    // workspaces' automations inside the default sandbox during boot.
    let owner = random_id();
    let leader = match claim_leadership(&config, &owner, true) {
        Ok(claimed) => claimed,
        Err(error) => {
            eprintln!("opencode-proxy: cannot claim automation lease: {error}");
            false
        }
    };
    let state = Arc::new(State {
        config: config.clone(),
        backends: Mutex::new(HashMap::new()),
        spawning: Mutex::new(HashSet::new()),
        next_port: AtomicU16::new(49400),
    });
    if let Err(error) = backend_port(&state, &config.default_dir) {
        panic!("default backend did not start: {error}");
    }
    let scheduler_state = state.clone();
    thread::spawn(move || scheduler(scheduler_state, owner, leader));
    let address: SocketAddr = format!("{}:{}", config.host, config.port)
        .parse()
        .expect("bad listen address");
    let mut addresses = vec![address];
    // Claim the default loopback port too, so a stray `serve --service` cannot
    // advertise a competing registration on it. Local clients use this socket.
    let loopback: SocketAddr = format!("127.0.0.1:{}", config.port)
        .parse()
        .expect("bad loopback address");
    if loopback != address {
        addresses.push(loopback);
    }

    let mut listeners = Vec::new();
    for address in addresses {
        match tokio::net::TcpListener::bind(address).await {
            Ok(listener) => listeners.push(listener),
            Err(error) if address == loopback => {
                eprintln!("opencode-proxy: cannot bind loopback: {error}")
            }
            Err(error) => panic!("cannot bind proxy: {error}"),
        }
    }
    let mut workers = Vec::new();
    for listener in listeners {
        let state = state.clone();
        workers.push(tokio::spawn(async move {
            loop {
                let (stream, _) = match listener.accept().await {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        eprintln!("opencode-proxy: accept failed: {error}");
                        continue;
                    }
                };
                let state = state.clone();
                tokio::spawn(async move {
                    let service = service_fn(move |request| serve(request, state.clone()));
                    if let Err(error) = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .with_upgrades()
                        .await
                    {
                        eprintln!("opencode-proxy: connection error: {error}");
                    }
                });
            }
        }));
    }
    for worker in workers {
        let _ = worker.await;
    }
}

/// The hyper service: collect the body, run the synchronous proxy logic off
/// the runtime, and turn its outcome into a response (including upgrades).
async fn serve(mut request: Request<Incoming>, state: Arc<State>) -> Result<Response<Body>, std::convert::Infallible> {
    let upgrade = hyper::upgrade::on(&mut request);
    let (parts, incoming) = request.into_parts();
    let method = parts.method.as_str().to_owned();
    let path = parts.uri.to_string();
    let body = incoming.collect().await.map(|data| data.to_bytes().to_vec()).unwrap_or_default();
    let outcome = tokio::task::spawn_blocking(move || {
        process(method, path, parts.headers, body, state)
    })
    .await
    .unwrap_or_else(|_| {
        Outcome::Response(json_response(500, json!({ "error": "proxy worker failed" })))
    });
    Ok(match outcome {
        Outcome::Response(response) => response,
        Outcome::Stream(stream) => {
            let mut response = Response::new(stream_body(stream.receiver));
            *response.status_mut() =
                StatusCode::from_u16(stream.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            for (name, value) in stream.headers {
                if let (Ok(name), Ok(value)) = (
                    HeaderName::from_bytes(name.as_bytes()),
                    HeaderValue::from_str(&value),
                ) {
                    response.headers_mut().insert(name, value);
                }
            }
            response
        }
        Outcome::Upgrade { headers, upstream } => {
            tokio::spawn(async move {
                match upgrade.await {
                    Ok(client) => pipe_upgrade(client, upstream).await,
                    Err(error) => eprintln!("opencode-proxy: upgrade failed: {error}"),
                }
            });
            let mut response = Response::new(empty_body());
            *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
            response
                .headers_mut()
                .insert("connection", HeaderValue::from_static("Upgrade"));
            response
                .headers_mut()
                .insert("upgrade", HeaderValue::from_static("websocket"));
            for (name, value) in headers {
                response.headers_mut().insert(name, value);
            }
            response
        }
    })
}
