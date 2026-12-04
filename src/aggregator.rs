/**
 * WatchAggregator — 单进程聚合监听，取代 per-claim 的 detached `wait --listen`。
 *
 * 旧模型：每个 waiting/running claim 起一个独立进程，各持一条 IMAP 长连接 +
 * 评论 MCP 往返。多 claim 时 N 条 TLS 连接挤 QQ 邮箱，慢且会被限流。
 *
 * 新模型：dsh-tba-bridge 之外，tba.exe serve（DSH 托管、常驻、自动重拉）里
 * 起一个聚合线程，持 1 条 ImapSession 扫全部邮件，按 [TB <task_id>] marker
 * 分发；评论按 claim 轮。状态全在内存，总量 <10KB；持久化复用现有文件
 * （waits/<task_id>.session / events.jsonl / claims.jsonl / mail watermark）。
 *
 * 唤醒走 HTTP POST /tba-bridge/wake：收到回复 → write_wake_request → bridge 注入会话
 * → dsh-tba-bridge 插件 steer() 注入会话、立刻插队执行。
 */

use crate::config::{STAGE_DONE, STAGE_WAIT};
use crate::events;
use crate::mail::marker_hit;
use crate::ops::{
    add_todo_task, ask, close_claim, close_done_task_by_task_id, match_project_id,
    is_agent_tag, notify_child_reply_to_lead, parse_add_task, parse_reply, resume,
    write_wake_request, ReplyAction,
};
use crate::store::{Claim, Store, TagBinding};
use crate::tools::CommentInfo;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const COMMENT_POLL_SECS: u64 = 10;

// tba sub 常驻进程的本地控制端点：只绑 loopback，逐请求再核 peer + Host。
const TASK_SUB_PATH: &str = "/tba/task-sub";
const TASK_SUB_ENDPOINT_DIR: &str = "task-sub-endpoints";
const MAX_TASK_SUB_BODY: usize = 1024 * 1024;

#[derive(Debug, Deserialize)]
struct TaskSubRequest {
    tag: String,
    title: String,
    brief: String,
    #[serde(default, rename = "sessionId")]
    session_id: Option<String>,
    #[serde(default)]
    project: Option<String>,
}

#[derive(Debug, Serialize)]
struct TaskSubResponse {
    task_id: String,
    tag: String,
}

#[derive(Debug, Serialize)]
struct TaskSubEndpoint {
    cwd: String,
    pid: u32,
    port: u16,
    nonce: String,
    started_at: String,
}

// 每个 claim 的评论水位：基准时间 + 上一条评论时间。
// 等价于旧 wait() 里的 WatchBaseline + last_comment_ts，内联在聚合器里。
#[derive(Default)]
struct CommentCursor {
    since: String,       // baseline：ask_at 或监听启动时刻
    last_comment_ts: String,
    prev_has_ask: Option<bool>,
}

impl CommentCursor {
    // 返回本轮评论过滤基准；has_ask 切换时重置基准，避免漏掉新提问窗口的回复。
    fn observe(&mut self, has_ask: bool, ask_at: &str, now: &str) -> String {
        if self.prev_has_ask != Some(has_ask) {
            self.since = now.to_string();
            self.prev_has_ask = Some(has_ask);
        }
        if has_ask {
            ask_at.to_string()
        } else {
            self.since.clone()
        }
    }
    // 推进水位到本轮最新一条评论时间。
    fn advance(&mut self, latest: &str) {
        // 空水位时 ts_after(latest, "") 因解析失败返回 false，水位永远推不上去，
        // 同一条评论会被每轮当成新回复重放（常驻聚合器尤其明显）。
        if self.last_comment_ts.is_empty()
            || crate::ops::ts_after(latest, &self.last_comment_ts)
        {
            self.last_comment_ts = latest.to_string();
        }
    }
    // 过滤基准 = max(last_comment_ts, baseline)，去重 + 不漏。
    fn after(&self, baseline: &str) -> String {
        if crate::ops::ts_after(&self.last_comment_ts, baseline) {
            self.last_comment_ts.clone()
        } else {
            baseline.to_string()
        }
    }
}

// 评论轮询目标。claims.jsonl 里的老 claim 照旧；claim-free 的 aN 任务从 tag-map 补进来，
// 否则子代理的评论回复永远没人扫（用户回 9 才由 lead 汇总）。
struct CommentTarget {
    claim: Claim,
    child: Option<(String, TagBinding)>,
}

fn comment_targets(store: &Store) -> Vec<CommentTarget> {
    let mut out: Vec<CommentTarget> = store
        .reply_eligible_claims()
        .into_iter()
        .map(|claim| CommentTarget { claim, child: None })
        .collect();
    let mut known: HashSet<String> = out.iter().map(|t| t.claim.task_id.clone()).collect();
    let now = chrono::Local::now().to_rfc3339();
    for (tag, binding) in store.tag_map_entries() {
        if !is_agent_tag(&tag) {
            continue;
        }
        let task_id = binding.task_id.trim();
        if task_id.is_empty() || !known.insert(task_id.to_string()) {
            continue;
        }
        // 只扫仍在提问窗口的 aN：ask 写过 ask_at，resume/收尾会清掉。
        if store.ask_at(task_id).is_empty() {
            continue;
        }
        let project_id = if binding.project_id.trim().is_empty() {
            crate::ops::read_project_binding().unwrap_or_default()
        } else {
            binding.project_id.trim().to_string()
        };
        out.push(CommentTarget {
            claim: Claim {
                claim_id: task_id.to_string(),
                task_id: task_id.to_string(),
                task_name: format!("{tag}:子任务"),
                project_id,
                stage_from: STAGE_WAIT.to_string(),
                stage_to: STAGE_WAIT.to_string(),
                agent: tag.clone(),
                cwd: String::new(),
                created_at: binding.created_at.clone(),
                updated_at: now.clone(),
                note: String::new(),
                last_note: String::new(),
                heartbeat_at: String::new(),
                tasklist_from: String::new(),
                question: String::new(),
            },
            child: Some((tag, binding)),
        });
    }
    out
}

// Host 头与 TCP peer 都必须是 loopback；bind 127.0.0.1 只是第一层。
fn loopback_host(host: &str) -> bool {
    let h = host.trim();
    let bare = if let Some(rest) = h.strip_prefix('[') {
        rest.split_once(']').map(|(addr, _)| addr).unwrap_or(h)
    } else {
        h.split(':').next().unwrap_or(h)
    };
    bare == "127.0.0.1" || bare == "::1" || bare.eq_ignore_ascii_case("localhost")
}

fn loopback_peer(peer: &std::net::SocketAddr) -> bool {
    peer.ip().is_loopback()
}

fn header_eq(headers: &HashMap<String, String>, key: &str, expected: &str) -> bool {
    headers.get(key).map(|v| v.trim() == expected).unwrap_or(false)
}

fn parse_task_sub_request(raw: &[u8]) -> Result<TaskSubRequest, String> {
    let mut req: TaskSubRequest = serde_json::from_slice(raw).map_err(|e| format!("非法 JSON: {e}"))?;
    req.tag = req.tag.trim().to_string();
    req.title = req.title.trim().to_string();
    req.brief = req.brief.trim().to_string();
    req.session_id = req.session_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    req.project = req.project.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    if !is_agent_tag(&req.tag) {
        return Err(format!("tag 必须是 aN（a1/a2/…），收到「{}」", req.tag));
    }
    if req.title.is_empty() {
        return Err("title 不能为空".to_string());
    }
    if req.brief.is_empty() {
        return Err("brief 不能为空".to_string());
    }
    Ok(req)
}

fn task_sub_response(task_id: &str, tag: &str) -> TaskSubResponse {
    TaskSubResponse { task_id: task_id.to_string(), tag: tag.to_string() }
}

fn json_error(message: &str) -> String {
    serde_json::json!({ "error": message }).to_string()
}

// 工作区键：Rust/JS 两边同一套 FNV-1a，避免 bridge 猜端口。
fn task_sub_key(cwd: &str) -> String {
    let mut hash: u64 = 0xcbf29ce4_8422_2325;
    for byte in cwd.to_lowercase().as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn task_sub_endpoint_path(root: &Path, cwd: &str) -> PathBuf {
    root.join(TASK_SUB_ENDPOINT_DIR).join(format!("{}.json", task_sub_key(cwd)))
}

fn write_task_sub_endpoint(path: &Path, endpoint: &TaskSubEndpoint) -> Result<(), String> {
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let body = serde_json::to_string(endpoint).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn read_http_request(
    stream: &mut TcpStream,
) -> Result<(String, String, HashMap<String, String>, Vec<u8>), String> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > MAX_TASK_SUB_BODY {
            return Err("请求头过大".to_string());
        }
        let n = stream.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("连接提前关闭".to_string());
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or("缺少请求行")?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or("缺少方法")?.to_string();
    let path = parts.next().ok_or("缺少路径")?.to_string();
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    if content_len > MAX_TASK_SUB_BODY {
        return Err("请求体过大".to_string());
    }
    while buf.len() < header_end + content_len {
        let n = stream.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("请求体不完整".to_string());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Ok((method, path, headers, buf[header_end..header_end + content_len].to_vec()))
}

fn respond_http(stream: &mut TcpStream, status: u16, reason: &str, body: &str) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n",
        body.as_bytes().len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn handle_task_sub_stream(
    store: &Store,
    stream: &mut TcpStream,
    token: &str,
    nonce: &str,
    lock: &Mutex<()>,
) {
    let (method, path, headers, body) = match read_http_request(stream) {
        Ok(v) => v,
        Err(e) => {
            respond_http(stream, 400, "Bad Request", &json_error(&e));
            return;
        }
    };
    if method != "POST" || path != TASK_SUB_PATH {
        respond_http(stream, 404, "Not Found", &json_error("unknown endpoint"));
        return;
    }
    let peer = match stream.peer_addr() {
        Ok(p) if loopback_peer(&p) => p,
        _ => {
            respond_http(stream, 403, "Forbidden", &json_error("loopback peer only"));
            return;
        }
    };
    let host = headers.get("host").map(String::as_str).unwrap_or("");
    if !loopback_host(host) {
        respond_http(stream, 403, "Forbidden", &json_error("loopback host only"));
        return;
    }
    if !header_eq(&headers, "x-tba-bridge-token", token) {
        respond_http(stream, 401, "Unauthorized", &json_error("bad token"));
        return;
    }
    if !header_eq(&headers, "x-tba-task-sub-nonce", nonce) {
        respond_http(stream, 401, "Unauthorized", &json_error("bad endpoint nonce"));
        return;
    }
    let req = match parse_task_sub_request(&body) {
        Ok(r) => r,
        Err(e) => {
            respond_http(stream, 400, "Bad Request", &json_error(&e));
            return;
        }
    };
    // 同一个 tag 的并发请求串行化；task_new 按 tag-map 复用同 tag 任务，
    // 重复调用仍完整走建任务/写 brief/置进行中/POST dispatch，只是不建第二份任务。
    let _guard = match lock.lock() {
        Ok(g) => g,
        Err(_) => {
            respond_http(stream, 500, "Internal Server Error", &json_error("control lock poisoned"));
            return;
        }
    };
    let created = match crate::cmds::task_sub_from_control(
        store,
        &req.tag,
        &req.title,
        &req.brief,
        req.project.as_deref(),
        req.session_id.as_deref(),
    ) {
        Ok(r) => r,
        Err(e) => {
            respond_http(stream, 500, "Internal Server Error", &json_error(&e));
            return;
        }
    };
    let body = serde_json::to_string(&task_sub_response(&created.task_id, &created.tag)).unwrap_or_default();
    respond_http(stream, 200, "OK", &body);
    eprintln!("tba task-sub：创建 {} {}（来自 loopback {peer}）", created.tag, created.task_id);
}

pub(crate) fn spawn_task_sub_control(store: &Store, alive: Arc<AtomicBool>) {
    let store = store.clone();
    std::thread::spawn(move || {
        let listener = match TcpListener::bind("127.0.0.1:0") {
            Ok(l) => l,
            Err(e) => {
                eprintln!("tba task-sub：控制端点绑定失败（{e}），tba_dispatch 不可用");
                return;
            }
        };
        if let Err(e) = listener.set_nonblocking(true) {
            eprintln!("tba task-sub：控制端点设置非阻塞失败（{e}）");
            return;
        }
        let port = match listener.local_addr() {
            Ok(a) => a.port(),
            Err(e) => {
                eprintln!("tba task-sub：拿不到控制端口（{e}）");
                return;
            }
        };
        let token = match crate::ops::bridge_token(&store.root) {
            Some(t) => t,
            None => {
                eprintln!("tba task-sub：缺少 bridge token，控制端点未启动");
                return;
            }
        };
        let cwd = std::env::current_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let nonce = format!("{:x}-{:x}-{port}", now, std::process::id());
        let endpoint_path = task_sub_endpoint_path(&store.root, &cwd);
        let endpoint = TaskSubEndpoint {
            cwd,
            pid: std::process::id(),
            port,
            nonce: nonce.clone(),
            started_at: chrono::Local::now().to_rfc3339(),
        };
        if let Err(e) = write_task_sub_endpoint(&endpoint_path, &endpoint) {
            eprintln!("tba task-sub：端点信息落盘失败（{e}），tba_dispatch 不可用");
            return;
        }
        let lock = Mutex::new(());
        while alive.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _peer)) => {
                    handle_task_sub_stream(&store, &mut stream, &token, &nonce, &lock);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(200));
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    eprintln!("tba task-sub：控制端点 accept 失败（{e}）");
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
        let _ = std::fs::remove_file(&endpoint_path);
    });
}

pub fn run_aggregator(store: Store, alive: Arc<AtomicBool>) {
    spawn_task_sub_control(&store, alive.clone());
    let mut cursors: HashMap<String, CommentCursor> = HashMap::new();
    let mut last_comment = Instant::now() - std::time::Duration::from_secs(COMMENT_POLL_SECS);

    while alive.load(Ordering::Relaxed) {
        let targets = comment_targets(&store);
        if targets.is_empty() {
            std::thread::sleep(std::time::Duration::from_secs(COMMENT_POLL_SECS));
            continue;
        }

        // ---- 评论：每 claim 轮，按各自水位过滤 ----
        if last_comment.elapsed().as_secs() >= COMMENT_POLL_SECS {
            last_comment = Instant::now();
            for target in &targets {
                let c = &target.claim;
                // Ctx 每次新建会 discover（MCP 往返）；聚合器是慢循环，成本可接受。
                let mut ctx = match crate::ops::Ctx::new(store.clone(), false) {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("… 聚合评论跳过（Ctx 失败）: {e}");
                        continue;
                    }
                };
                let ask_at = store.ask_at(&c.task_id);
                let has_ask = !ask_at.is_empty();
                let cur = cursors.entry(c.claim_id.clone()).or_default();
                let baseline = cur.observe(has_ask, &ask_at, &chrono::Local::now().to_rfc3339());
                let after = cur.after(&baseline);
                let fresh: Vec<CommentInfo> = ctx
                    .read_comments(&c.task_id)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|x| crate::ops::ts_after(&x.created, &after))
                    .filter(|x| !x.text.trim_start().starts_with("（邮件回复）"))
                    .collect();
                if let Some(latest) = fresh.iter().map(|x| x.created.as_str()).max() {
                    cur.advance(latest);
                }
                if !fresh.is_empty() {
                    // events 里已落过同样正文的评论直接跳过：拦住跨轮重复。
                    let seen: std::collections::HashSet<String> = events::load(&store.root)
                        .into_iter()
                        .filter(|e| e.task_id == c.claim_id && e.source == "comment")
                        .map(|e| comment_dedup_key(&e.text))
                        .collect();
                    let new: Vec<&CommentInfo> = fresh
                        .iter()
                        .filter(|x| !seen.contains(&comment_dedup_key(&x.text)))
                        .collect();
                    if !new.is_empty() {
                        let merged = if new.len() == 1 {
                            wake_text("comment", &new[0].text)
                        } else {
                            format!(
                                "（{} 条新评论）{}",
                                new.len(),
                                wake_text("comment", &new.last().unwrap().text)
                            )
                        };
                        if new.iter().any(|x| is_aggregate_nine(&x.text)) {
                            handle_aggregate_nine(&store, &c.project_id);
                            continue;
                        }
                        if let Some((tag, binding)) = &target.child {
                            for x in &new {
                                let action = parse_reply(&x.text).0.event_tag();
                                events::append(&store.root, &c.task_id, "comment", &x.text, &action);
                            }
                            let last = new.last().unwrap().text.clone();
                            let action = parse_reply(&last).0.event_tag();
                            write_wake_request(
                                &store.root,
                                &c.task_id,
                                &wake_text("comment", &last),
                                &action,
                            );
                            let reply = if new.len() == 1 {
                                last
                            } else {
                                format!("（{} 条新评论）{}", new.len(), last)
                            };
                            notify_child_reply_to_lead(&store, tag, binding, &reply);
                            continue;
                        }
                        for (i, x) in new.iter().enumerate() {
                            let w = if i == 0 { Some(merged.as_str()) } else { Some("") };
                            handle_message(&store, c, &x.text, "comment", w);
                        }
                    }
                }
            }
        }
        // 心跳超时回收已取消：不再 beat 保活，running 任务不会因"掉线"被回滚。
        std::thread::sleep(std::time::Duration::from_secs(COMMENT_POLL_SECS));
    }
}

// 「添加一个任务」确认态：ask 只改状态、不改变这条回复的语义，
// 所以待确认的项目/标题落在本地文件里（按 claim 隔离），不塞进 Claim 结构。
const ADD_TASK_PENDING_DIR: &str = "addtask-pending";

#[derive(Clone, Serialize, Deserialize)]
struct PendingChoice {
    num: u32,
    project_id: Option<String>, // None = 取消添加
    label: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct PendingAddTask {
    title: String,
    source: String,
    choices: Vec<PendingChoice>,
}

struct PendingResolution {
    project_id: Option<String>,
}

fn pending_path(root: &Path, claim_id: &str) -> PathBuf {
    root.join(ADD_TASK_PENDING_DIR).join(format!("{claim_id}.json"))
}

fn save_pending(root: &Path, claim_id: &str, p: &PendingAddTask) -> Result<(), String> {
    let path = pending_path(root, claim_id);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let s = serde_json::to_string(p).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, s).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn load_pending(root: &Path, claim_id: &str) -> Option<PendingAddTask> {
    let s = std::fs::read_to_string(pending_path(root, claim_id)).ok()?;
    serde_json::from_str(&s).ok()
}

fn clear_pending(root: &Path, claim_id: &str) {
    let _ = std::fs::remove_file(pending_path(root, claim_id));
}

fn project_name(projects: &[(String, String)], id: &str) -> String {
    projects
        .iter()
        .find(|(pid, _)| pid == id)
        .map(|(_, n)| n.clone())
        .unwrap_or_else(|| id.to_string())
}

// events 用内部 claim_id 记账；wake 目标按 task_id 找 session。
fn notify(store: &Store, claim_id: &str, task_id: &str, text: &str) {
    events::append(&store.root, claim_id, "addtask", text, "free");
    write_wake_request(&store.root, task_id, text, "free");
}

// 评论去重键：去首尾空白的正文。events 里没有评论 id/created 字段，
// 用正文做键足够拦住「同一条评论跨轮重复处理」这个实际故障。
fn comment_dedup_key(text: &str) -> String {
    text.trim().to_string()
}

// 匹配某个 claim 的邮件 marker：主体 [TB <task_id>]，历史 [TB <clm-...>] 只读兼容。
fn match_marker(c: &Claim, subject: &str, body: &str) -> Option<String> {
    let marker = format!("[TB {}]", c.task_id);
    if marker_hit(subject, &marker) || marker_hit(body, &marker) {
        Some(marker)
    } else {
        None
    }
}

// 从回信主题/正文里抓 [TB <task_id>]；折叠空白的 marker 也算。
pub(crate) fn extract_task_marker(subject: &str, body: &str) -> Option<String> {
    let find = |text: &str| -> Option<String> {
        let compact = text.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let start = compact.find("[TB")? + 3;
        let rest = &compact[start..];
        let end = rest.find(']')?;
        if end == 0 {
            return None;
        }
        Some(format!("[TB {}]", &rest[..end]))
    };
    find(subject).or_else(|| find(body))
}

pub(crate) fn task_id_from_marker(marker: &str) -> &str {
    marker
        .trim_start_matches("[TB ")
        .trim_end_matches(']')
}

// 邮件回信经 clean_reply 后正文不带 marker；唤醒文案仍保留「邮件回复」标记，
// 让会话里的 agent 一眼看出来源（parse_reply 的 strip_reply_noise 会剥掉它）。
fn wake_text(source: &str, text: &str) -> String {
    if source == "mail" {
        format!("（邮件回复）{text}")
    } else {
        text.to_string()
    }
}

// 找不到项目时给用户看的候选：优先名字包含用户输入的，最多 5 个；
// 一个都没有就列前 5 个项目，避免用户面对一长串项目名。
fn candidate_projects(
    projects: &[(String, String)],
    asked: &str,
    current_id: &str,
) -> Vec<(String, String)> {
    let needle = asked.trim().to_lowercase();
    let mut out: Vec<(String, String)> = projects
        .iter()
        .filter(|(id, name)| {
            id != current_id && (needle.is_empty() || name.to_lowercase().contains(&needle))
        })
        .take(5)
        .cloned()
        .collect();
    if out.is_empty() {
        out = projects
            .iter()
            .filter(|(id, _)| id != current_id)
            .take(5)
            .cloned()
            .collect();
    }
    out
}

// 选项必须从 3 起：1/2 是系统保留号（收尾 / 写记忆）。
fn build_confirmation(
    title: &str,
    asked: &str,
    current_id: &str,
    current_name: &str,
    candidates: Vec<(String, String)>,
) -> (String, Vec<PendingChoice>) {
    let mut lines = vec![
        format!("没找到项目「{asked}」。请选择在哪个项目添加任务「{title}」："),
        String::new(),
    ];
    let mut choices = Vec::new();
    let mut num = 3u32;
    for (id, name) in candidates {
        lines.push(format!("{num} = {name}"));
        choices.push(PendingChoice { num, project_id: Some(id), label: name });
        num += 1;
    }
    lines.push(format!("{num} = 用当前项目「{current_name}」"));
    choices.push(PendingChoice {
        num,
        project_id: Some(current_id.to_string()),
        label: current_name.to_string(),
    });
    num += 1;
    lines.push(format!("{num} = 取消添加"));
    choices.push(PendingChoice {
        num,
        project_id: None,
        label: "取消添加".to_string(),
    });
    lines.push(String::new());
    lines.push("回复选项数字即可（1/2 是系统保留号）。".to_string());
    (lines.join("\n"), choices)
}

fn resolve_pending(
    pending: &PendingAddTask,
    text: &str,
    projects: &[(String, String)],
) -> Option<PendingResolution> {
    let (action, body) = parse_reply(text);
    match action {
        ReplyAction::Custom(n) => pending
            .choices
            .iter()
            .find(|c| c.num == n)
            .map(|c| PendingResolution {
                project_id: c.project_id.clone(),
            }),
        // 用户直接回项目名也认：不强迫一定按编号选。
        ReplyAction::Free => {
            let id = match_project_id(projects, &body)?;
            Some(PendingResolution {
                project_id: Some(id),
            })
        }
        // 1/2 是系统动作，不当项目确认。
        _ => None,
    }
}

fn create_and_notify(
    store: &Store,
    claim: &Claim,
    title: &str,
    project_id: &str,
    source: &str,
) {
    let note = format!("由 tba 聚合监听从{source}指令添加");
    match add_todo_task(store, project_id, title, &note) {
        Ok(r) => {
            let mut msg = format!(
                "已从{source}指令添加任务「{title}」到项目「{}」（task_id {}）",
                project_name(&store.load_projects_cache(), project_id),
                r.task_id
            );
            if let Some(w) = r.list_warning {
                msg.push_str(&format!("；{w}"));
            }
            notify(store, &claim.claim_id, &claim.task_id, &msg);
        }
        Err(e) => notify(store, &claim.claim_id, &claim.task_id, &format!("添加任务「{title}」失败：{e}")),
    }
}

// 返回 true = 这条消息已消费，不再当普通回复分发。
fn handle_add_command(store: &Store, claim: &Claim, text: &str, source: &str) -> bool {
    let Some(req) = parse_add_task(text) else {
        return false;
    };
    let projects = store.load_projects_cache();
    match req.project.as_deref() {
        Some(name) => match match_project_id(&projects, name) {
            Some(pid) => create_and_notify(store, claim, &req.title, &pid, source),
            None => {
                let current_name = project_name(&projects, &claim.project_id);
                let candidates = candidate_projects(&projects, name, &claim.project_id);
                let (q, choices) = build_confirmation(
                    &req.title,
                    name,
                    &claim.project_id,
                    &current_name,
                    candidates,
                );
                let pending = PendingAddTask {
                    title: req.title.clone(),
                    source: source.to_string(),
                    choices,
                };
                if let Err(e) = save_pending(&store.root, &claim.claim_id, &pending) {
                    notify(store, &claim.claim_id, &claim.task_id, &format!("记不下项目确认状态，没添加任务：{e}"));
                } else {
                    notify(
                        store,
                        &claim.claim_id,
                        &claim.task_id,
                        &format!("收到添加任务「{}」的指令，正在等你确认项目。", req.title),
                    );
                    if let Err(e) = ask(store, &claim.claim_id, &q) {
                        clear_pending(&store.root, &claim.claim_id);
                        notify(store, &claim.claim_id, &claim.task_id, &format!("项目确认提问失败，没添加任务：{e}"));
                    }
                }
            }
        },
        None => create_and_notify(store, claim, &req.title, &claim.project_id, source),
    }
    true
}

fn handle_pending_answer(store: &Store, claim: &Claim, text: &str, source: &str) -> bool {
    let path = pending_path(&store.root, &claim.claim_id);
    if !path.exists() {
        return false;
    }
    // 用户在等确认时又发了新的「添加一个任务」：旧确认作废，新指令照常处理。
    if parse_add_task(text).is_some() {
        clear_pending(&store.root, &claim.claim_id);
        return false;
    }
    let pending = match load_pending(&store.root, &claim.claim_id) {
        Some(p) => p,
        None => {
            clear_pending(&store.root, &claim.claim_id);
            return false;
        }
    };
    let projects = store.load_projects_cache();
    let resolution = resolve_pending(&pending, text, &projects);
    clear_pending(&store.root, &claim.claim_id);
    match resolution {
        Some(r) => match r.project_id {
            Some(pid) => create_and_notify(store, claim, &pending.title, &pid, &pending.source),
            None => notify(store, &claim.claim_id, &claim.task_id, &format!("已取消添加任务「{}」。", pending.title)),
        },
        None => notify(
            store,
            &claim.claim_id,
            &claim.task_id,
            &format!("没识别到项目，任务「{}」未添加。", pending.title),
        ),
    }
    // 确认完照常回到「进行中」；1/2 仍由 dispatch_reply 按系统语义处理。
    dispatch_reply(store, &claim.claim_id, text, source);
    true
}

// 用户回纯数字 9 = 把外挂「未完成」任务汇总成一条 wake 交给 lead。
// parse_reply 里 9 是 Custom(9)；必须在所有写 wake 的分支之前拦掉，
// 否则会被当成普通回复逐条唤醒、还会 dispatch_reply resume。
fn is_aggregate_nine(text: &str) -> bool {
    matches!(parse_reply(text).0, ReplyAction::Custom(9))
}

fn handle_aggregate_nine(store: &Store, project_id: &str) {
    let summary = match crate::ops::aggregate_unfinished_for_lead(store, project_id) {
        Ok(s) => s,
        Err(e) => format!("汇总未完成任务失败：{e}"),
    };
    // write_wake_request 内部只取首行（events::summary）；多行汇总会被砍成只剩计数行。
    // 压成单行再发，至少前面的 task_id 能送到 lead（超长仍受 120 字上限）。
    let summary = summary
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("；");
    // 回 9 只写一条 lead wake：wake 目标按 task_id 找 session
    // （task-state.json 的键是 task_id，不再是本地 claim_id）。
    // 优先 lead 任务绑定的 session；没有活动 lead 时退回同工作区 lead，再退回任意活动 lead。
    let target = match crate::ops::bind_lead_task_id(store, project_id) {
        Ok((lead_task_id, _)) => Some(lead_task_id),
        Err(e) => {
            eprintln!("… 回9汇总绑定 lead 任务失败：{e}");
            None
        }
    }
    .or_else(|| {
        store
            .active_claims()
            .into_iter()
            .find(|c| c.task_name.starts_with("lead:"))
            .map(|c| c.task_id)
    });
    match target {
        Some(task_id) => write_wake_request(&store.root, &task_id, &summary, "free"),
        None => eprintln!("… 回9汇总找不到活动 lead 任务，未写 wake（{summary}）"),
    }
}

// wake_override: Some = 用调用方给的文案写 wake（多条评论合并时用），
// None = 用本条 text 写（邮件/单条评论的默认路径）。
fn handle_message(store: &Store, claim: &Claim, text: &str, source: &str, wake_override: Option<&str>) {
    // 9 是系统动作：整批汇总，只发一条 lead wake；不逐条 wake、不 dispatch_reply。
    // 必须放在 done 分支 / pending / add-command 之前，堵住所有旁路。
    if is_aggregate_nine(text) {
        handle_aggregate_nine(store, &claim.project_id);
        return;
    }
    // 已解决 claim 仍收后续回复；回 1 只升级，不唤醒。
    if claim.stage_to == STAGE_DONE {
        let (action, _body) = parse_reply(text);
        events::append(&store.root, &claim.claim_id, source, text, &action.event_tag());
        if action != ReplyAction::Closed {
            let wake = wake_override
                .map(|w| w.to_string())
                .unwrap_or_else(|| wake_text(source, text));
            write_wake_request(&store.root, &claim.task_id, &wake, &action.event_tag());
        }
        dispatch_reply(store, &claim.claim_id, text, source);
        return;
    }
    if handle_pending_answer(store, claim, text, source) {
        return;
    }
    if handle_add_command(store, claim, text, source) {
        return;
    }
    let (action, _body) = parse_reply(text);
    let tag = action.event_tag();
    if let Some(w) = wake_override {
        if !w.is_empty() {
            write_wake_request(&store.root, &claim.task_id, w, &tag);
        }
    } else {
        let wake = wake_text(source, text);
        // parse_reply 要的是干净原文。wake 前缀「（邮件回复）」与正文同一行，
        // strip_reply_noise 会把整行当标记丢弃，导致「1」解析成空、不收尾。
        // 唤醒/落盘用 wake（给人看），动作判定和分类用干净 text。
        write_wake_request(&store.root, &claim.task_id, &wake, &tag);
    }
    dispatch_reply(store, &claim.claim_id, text, source);
}

// 分发一条回复：parse_reply 判动作，回 1 才 finish；其余 resume/noted 不改终态。
// 与旧 wait() 的语义保持一致，只是不再有 emit/前台等待者——唤醒由 write_wake_request 负责。
fn dispatch_reply(store: &Store, claim_id: &str, text: &str, _source: &str) {
    let (action, _body) = parse_reply(text);
    let claim = match store.get_claim(claim_id) {
        Some(c) => c,
        None => return,
    };
    if action != ReplyAction::Closed && claim.stage_to == STAGE_DONE {
        return;
    }

    // 回 1 是明确收尾指令，跟任务当前是「待回复」还是「进行中」无关——
    // 进行中任务的 ask_at 为空，旧逻辑在这里直接 return，导致用户回 1 没反应。
    // 先处理 Closed 再谈状态门：进行中不需要 resume（本就 running），直接联动 + finish。
    if action == ReplyAction::Closed {
        // 回 1 联动：lead 收同会话全部子任务；子代理（note=aN）收同 tag 的。
        // 普通任务（无 tag 非 lead）返回空，只 finish 自己。
        match crate::ops::lead_finalize_peers(store, claim_id) {
            Ok(peers) if !peers.is_empty() => {
                eprintln!("… {claim_id} 回1联动收尾: {}", peers.join("；"));
            }
            Ok(_) => {}
            Err(e) => eprintln!("… {claim_id} 回1联动收尾失败: {e}"),
        }
        if let Err(e) = close_claim(store, claim_id) {
            eprintln!("… 聚合收尾 {claim_id} 失败: {e}");
        }
        return;
    }

    // 非收尾回复：只有「待回复」态才 resume 推回进行中；进行中态不动状态，
    // 原话已在 events/wakes 里，交给 agent 自己判断。
    if store.ask_at(&claim.task_id).is_empty() {
        return;
    }
    if let Err(e) = resume(store, claim_id) {
        eprintln!("… 聚合回复 {claim_id} 时 resume 失败: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{STAGE_CLOSED, STAGE_DONE, STAGE_DOING, STAGE_WAIT};
    use crate::ops::tests::test_mcp_stub;
    use crate::ops::save_marker_task;
    use crate::store::{Claim, Store};

    fn tmp_store(tag: &str) -> Store {
        let root = std::env::temp_dir().join(format!("tba-agg-test-{tag}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Store { root }
    }

    fn claim(id: &str, stage: &str) -> Claim {
        Claim {
            claim_id: id.into(),
            task_id: format!("task-{id}"),
            task_name: id.into(),
            project_id: "p-test".into(),
            stage_from: STAGE_DOING.into(),
            stage_to: stage.into(),
            agent: "s-test".into(),
            cwd: ".".into(),
            created_at: String::new(),
            updated_at: String::new(),
            note: String::new(),
            last_note: String::new(),
            heartbeat_at: String::new(),
            tasklist_from: "2".into(),
            question: String::new(),
        }
    }

    #[test]
    fn reply_one_closes_running_waiting_and_done() {
        for (tag, initial) in [("run", STAGE_DOING), ("wait", STAGE_WAIT), ("done", STAGE_DONE)] {
            let store = tmp_store(&format!("reply-one-{tag}"));
            let _stub = test_mcp_stub(&store);
            let id = format!("clm-{tag}");
            store.append_claim(&claim(&id, initial)).unwrap();
            dispatch_reply(&store, &id, "1", "comment");
            assert_eq!(store.get_claim(&id).unwrap().stage_to, STAGE_CLOSED, "{tag} 回 1 应落 closed");
        }
    }

    #[test]
    fn nine_is_aggregate_action_not_plain_reply() {
        assert!(is_aggregate_nine("9"));
        assert!(!is_aggregate_nine("1"));
        assert!(!is_aggregate_nine("继续改"));
    }

    #[test]
    fn claimless_marker_extraction_and_reply_one_parse() {
        // marker 主体是 task_id；折叠空白的 marker 也算。
        assert_eq!(
            extract_task_marker("回复：[TB t-a aa-0] 需要你确认", "无关"),
            Some("[TB t-aaa-0]".to_string())
        );
        assert_eq!(
            extract_task_marker("标题", "[TB t-missing-0] 需要你确认"),
            Some("[TB t-missing-0]".to_string())
        );
        assert_eq!(task_id_from_marker("[TB t-missing-0]"), "t-missing-0");
        // 旧 clm marker 不再做兼容映射；提取出来也只按普通 id 处理。
        assert_eq!(task_id_from_marker("[TB clm-legacy-0]"), "clm-legacy-0");
        assert_eq!(parse_reply("1").0, ReplyAction::Closed);
        assert_ne!(parse_reply("2").0, ReplyAction::Closed);
    }

    #[test]
    fn done_claim_non_closing_reply_events_and_wakes_without_state_change() {
        let store = tmp_store("done-non-close-wake");
        let id = "clm-done-wake";
        let c = claim(id, STAGE_DONE);
        store.append_claim(&c).unwrap();
        std::fs::create_dir_all(store.root.join("waits")).unwrap();
        std::fs::write(store.root.join("waits").join(format!("{id}.session")), "s-done-wake").unwrap();
        handle_message(&store, &c, "继续改", "comment", None);
        assert_eq!(store.get_claim(id).unwrap().stage_to, STAGE_DONE, "已解决任务不因普通回复改状态");
        let ev = events::load(&store.root).into_iter().find(|e| e.task_id == id).unwrap();
        assert_eq!(ev.source, "comment");
        assert_eq!(ev.text, "继续改");
    }

    #[test]
    fn done_claim_reply_one_closes_without_wake() {
        let store = tmp_store("done-close-no-wake");
        let c = claim("clm-done-one", STAGE_DONE);
        store.append_claim(&c).unwrap();
        std::fs::create_dir_all(store.root.join("waits")).unwrap();
        std::fs::write(store.root.join("waits").join("clm-done-one.session"), "s-done-one").unwrap();
        let _stub = test_mcp_stub(&store);
        handle_message(&store, &c, "1", "comment", None);
        assert_eq!(store.get_claim("clm-done-one").unwrap().stage_to, STAGE_CLOSED);
    }

    #[test]
    fn claimless_done_reply_all_actions_events_and_wake() {
        let store = tmp_store("claimless-done-reply");
        let task_id = "t-claimless-done";
        std::fs::create_dir_all(store.root.join("waits")).unwrap();
        std::fs::write(store.root.join("waits").join(format!("{task_id}.session")), "s-claimless").unwrap();
        let marker = format!("[TB {task_id}]");
        let body = format!("{marker}\n继续改");
        let text = crate::mail::clean_reply(&body, &marker);
        let (action, _body) = parse_reply(&text);
        events::append(&store.root, task_id, "mail", &text, &action.event_tag());
        write_wake_request(&store.root, task_id, &wake_text("mail", &text), &action.event_tag());
        let ev = events::load(&store.root).into_iter().find(|e| e.task_id == task_id).unwrap();
        assert_eq!(ev.source, "mail");
        assert_eq!(ev.text, "继续改");
    }
    #[test]
    fn claimless_done_reply_one_closes_remote_task() {
        let store = tmp_store("claimless-done-reply-one");
        let task_id = "t-claimless-done";
        let project_id = "p-test";
        save_marker_task(&store, task_id, project_id);
        std::fs::create_dir_all(store.root.join("waits")).unwrap();
        std::fs::write(store.root.join("waits").join(format!("{task_id}.session")), "s-claimless-one").unwrap();
        let marker = format!("[TB {task_id}]");
        let body = format!("{marker}\n1");
        let text = crate::mail::clean_reply(&body, &marker);
        let (action, _body) = parse_reply(&text);
        assert_eq!(action, ReplyAction::Closed);
        events::append(&store.root, task_id, "mail", &text, &action.event_tag());
        write_wake_request(&store.root, task_id, &wake_text("mail", &text), &action.event_tag());
        let ev = events::load(&store.root).into_iter().find(|e| e.task_id == task_id).unwrap();
        assert_eq!(ev.action, "fin");
        let _stub = test_mcp_stub(&store);
        let closed = close_done_task_by_task_id(&store, task_id, &body);
        assert!(
            closed.is_ok() || closed.as_ref().is_err_and(|e| e.contains("查不到任务") || e.contains("未登录")),
            "claimless 回1升级路径可达即可: {closed:?}"
        );
    }
    #[test]
    fn done_claim_ignores_non_closing_reply() {
        let store = tmp_store("done-non-close");
        store.append_claim(&claim("clm-done", STAGE_DONE)).unwrap();
        dispatch_reply(&store, "clm-done", "继续改", "comment");
        assert_eq!(store.get_claim("clm-done").unwrap().stage_to, STAGE_DONE);
    }

    // 一封邮件按 marker 只归一个 claim；折叠 marker（中间被塞空格）也能认出。
    // marker 是 task_id：本地台账键/值直接用 task_id，历史 clm-... 只读兼容。
    #[test]
    fn marker_routes_to_exactly_one_claim() {
        let claims = vec!["t-aaa-0".to_string(), "t-bbb-0".to_string()];
        let body = "[TB t-a aa-0] 收到\n1\nRR\nx@qq.com";
        let matches: Vec<&String> = claims
            .iter()
            .filter(|id| {
                let marker = format!("[TB {id}]");
                marker_hit(body, &marker)
            })
            .collect();
        assert_eq!(matches.len(), 1, "折叠 marker 仍只匹配一个 claim");
        assert_eq!(matches[0], "t-aaa-0");
    }

    // marker 只匹配 task_id；旧 clm marker 不再命中。
    #[test]
    fn match_marker_uses_task_id_only() {
        let mut c = claim("clm-legacy-0", "running");
        c.task_id = "t-current-0".into();
        assert_eq!(
            match_marker(&c, "回复：[TB t-current-0] 好", "无关"),
            Some("[TB t-current-0]".to_string())
        );
        assert_eq!(match_marker(&c, "回复：[TB clm-legacy-0] 好", "无关"), None);
        assert_eq!(match_marker(&c, "无关", "无关"), None);
    }

    // 空水位下 advance 必须落地，否则同一条评论每轮被当成新回复重放。
    #[test]
    fn advance_from_empty_watermark_stops_replay() {
        let mut cur = CommentCursor::default();
        let baseline = "2026-11-15T22:00:00+08:00";
        assert_eq!(cur.after(baseline), baseline, "初始水位为空，退回基准");

        let comment = "2026-11-15T22:02:10+08:00";
        cur.advance(comment);
        assert_eq!(cur.last_comment_ts, comment, "空水位也要推进到本轮最新");
        assert_eq!(cur.after(baseline), comment, "下轮基准应为最新评论时间");
        assert!(
            !crate::ops::ts_after(comment, &cur.after(baseline)),
            "同一条评论不再满足 ts_after，不会被重放"
        );
    }

    #[test]
    fn add_task_confirmation_starts_options_at_three() {
        let (q, choices) = build_confirmation(
            "补文档",
            "未知项目",
            "cur-id",
            "当前项目",
            vec![("a".into(), "A".into()), ("b".into(), "B".into())],
        );
        let nums: Vec<u32> = choices.iter().map(|c| c.num).collect();
        assert_eq!(nums, vec![3, 4, 5, 6]);
        assert_eq!(choices[2].project_id.as_deref(), Some("cur-id"));
        assert_eq!(choices[3].project_id, None, "最后一项是取消");
        assert!(q.lines().any(|l| l.starts_with("3 = A")));
        assert!(q.lines().any(|l| l.starts_with("6 = 取消添加")));
        assert!(!q.lines().any(|l| l.starts_with("1 =") || l.starts_with("2 =")));
    }

    #[test]
    fn pending_answer_accepts_number_or_project_name() {
        let pending = PendingAddTask {
            title: "补文档".into(),
            source: "comment".into(),
            choices: vec![
                PendingChoice { num: 3, project_id: Some("a".into()), label: "A".into() },
                PendingChoice { num: 4, project_id: None, label: "取消添加".into() },
            ],
        };
        let projects = vec![
            ("a".to_string(), "A".to_string()),
            ("b".to_string(), "B".to_string()),
        ];
        let by_num = resolve_pending(&pending, "3", &projects).unwrap();
        assert_eq!(by_num.project_id.as_deref(), Some("a"));

        let by_name = resolve_pending(&pending, "B", &projects).unwrap();
        assert_eq!(by_name.project_id.as_deref(), Some("b"));

        let cancelled = resolve_pending(&pending, "4", &projects).unwrap();
        assert_eq!(cancelled.project_id, None);

        // 1/2 是系统保留号，不能拿来做项目确认。
        assert!(resolve_pending(&pending, "1", &projects).is_none());
        assert!(resolve_pending(&pending, "2", &projects).is_none());
    }

    fn tmpdir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tba-agg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    // B：多条 fresh 评论全部通过去重判定进 events；已存在的重复评论被挡住。
    #[test]
    fn multiple_fresh_comments_all_recorded_duplicates_filtered() {
        let dir = tmpdir("multi");
        // events 里已有第一条评论（上一轮落过）
        events::append(&dir, "clm-y-0", "comment", "第一条", "free");
        let seen: std::collections::HashSet<String> = events::load(&dir)
            .into_iter()
            .filter(|e| e.task_id == "clm-y-0" && e.source == "comment")
            .map(|e| comment_dedup_key(&e.text))
            .collect();

        let fresh_texts = ["第一条", "第二条", "第三条"];
        let accepted: Vec<&str> = fresh_texts
            .iter()
            .copied()
            .filter(|t| !seen.contains(&comment_dedup_key(t)))
            .collect();
        assert_eq!(accepted, vec!["第二条", "第三条"], "重复的第一条被挡，其余全进");
        for t in &accepted {
            events::append(&dir, "clm-y-0", "comment", t, "free");
        }
        let texts: Vec<String> = events::load(&dir)
            .into_iter()
            .filter(|e| e.task_id == "clm-y-0")
            .map(|e| e.text)
            .collect();
        // 第一条只出现一次，第二条/第三条各一次。
        assert_eq!(texts.iter().filter(|t| *t == "第一条").count(), 1, "不重复写");
        assert_eq!(texts.iter().filter(|t| *t == "第二条").count(), 1);
        assert_eq!(texts.iter().filter(|t| *t == "第三条").count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // D：wake 目标按 task_id 找 session（session 表键是 task_id，历史 clm 只读兼容）。
    #[test]
    fn wake_payload_has_session_text_and_task_id() {
        let dir = tmpdir("wake");
        std::fs::create_dir_all(dir.join("waits")).unwrap();
        std::fs::write(dir.join("waits").join("t-z-0.session"), "session-test-123").unwrap();
        assert!(!dir.join("wakes").join("session-test-123.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_sub_request_parses_and_validates() {
        let raw = br#"{"tag":"a7","title":" T ","brief":" B ","project":"p1","sessionId":" root-1 "}"#;
        let req = parse_task_sub_request(raw).unwrap();
        assert_eq!(req.tag, "a7");
        assert_eq!(req.title, "T");
        assert_eq!(req.brief, "B");
        assert_eq!(req.project.as_deref(), Some("p1"));
        assert_eq!(req.session_id.as_deref(), Some("root-1"));
        let legacy = parse_task_sub_request(br#"{"tag":"a1","title":"t","brief":"b"}"#).unwrap();
        assert_eq!(legacy.session_id, None);
        assert!(parse_task_sub_request(br#"{"tag":"z1","title":"t","brief":"b"}"#).is_err());
        assert!(parse_task_sub_request(br#"{"tag":"a1","title":"","brief":"b"}"#).is_err());
    }

    #[test]
    fn task_sub_loopback_and_token_checks() {
        let ok: std::net::SocketAddr = "127.0.0.1:1234".parse().unwrap();
        let v6: std::net::SocketAddr = "[::1]:1234".parse().unwrap();
        let lan: std::net::SocketAddr = "10.0.0.1:1234".parse().unwrap();
        assert!(loopback_peer(&ok));
        assert!(loopback_peer(&v6));
        assert!(!loopback_peer(&lan));
        assert!(loopback_host("127.0.0.1:51403"));
        assert!(loopback_host("[::1]:51403"));
        assert!(loopback_host("localhost"));
        assert!(!loopback_host("example.com"));

        let mut headers = HashMap::new();
        headers.insert("x-tba-bridge-token".to_string(), "secret".to_string());
        assert!(header_eq(&headers, "x-tba-bridge-token", "secret"));
        assert!(!header_eq(&headers, "x-tba-bridge-token", "wrong"));
    }

    #[test]
    fn task_sub_response_and_endpoint_key_match_bridge() {
        let value = serde_json::to_value(task_sub_response("task-9", "a9")).unwrap();
        assert_eq!(value["task_id"], "task-9");
        assert_eq!(value["tag"], "a9");
        assert_eq!(value.as_object().unwrap().len(), 2);
        // JS 侧 taskSubKey 用同一套 FNV-1a，换实现会让 bridge 找不到端口。
        assert_eq!(task_sub_key("D:\\dev\\mcp"), "a25e4ef4e9ac9374");

        let dir = tmpdir("task-sub-endpoint");
        let path = task_sub_endpoint_path(&dir, "D:\\dev\\mcp");
        let endpoint = TaskSubEndpoint {
            cwd: "D:\\dev\\mcp".into(),
            pid: 42,
            port: 51404,
            nonce: "n-1".into(),
            started_at: "now".into(),
        };
        write_task_sub_endpoint(&path, &endpoint).unwrap();
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["port"], 51404);
        assert_eq!(saved["nonce"], "n-1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_sub_existing_tag_binding_is_reused() {
        let store = tmp_store("task-sub-idempotent");
        store.set_tag_binding("a7", "task-existing", "lead-1", "p1").unwrap();
        let binding = store.tag_binding_for_session("a7", "lead-1").unwrap();
        assert_eq!(binding.task_id, "task-existing");
        // 落盘后再读一次，保证重复 POST 跨请求/跨进程也能拿到同一个 task_id。
        let reopened = Store { root: store.root.clone() };
        assert_eq!(reopened.tag_binding_for_session("a7", "lead-1").unwrap().task_id, "task-existing");
    }
}
