//! mortis sink 的 WS 数据源：连 mortis-memory.exe 的 WS server，收 task 帧。
//! smsg 主动消息链：bridge 把子代理显式 smsg(from,botid,msg) 写入 outbox；这里
//! 以 {type:"smsg"} 帧原样转给 mortis-memory，不再走「末句 done」、不唤醒 lead。
//! from=群/用户来源号，botid=Koishi "<platform>:<selfId>"（platform 语义在冒号前）。
//! msg 原样保留 [pic=<hash>.<jpg/png/gif>] / [video=<name>] / [audio=<name>] 媒体标记。

use crate::store::Store;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{interval, sleep, timeout};
use tokio_tungstenite::tungstenite::Message;

const SCAN_SECS: u64 = 1;
const HEARTBEAT_SECS: u64 = 30;
const TASK_TIMEOUT_SECS: u64 = 60;
const SEEN_TTL_SECS: i64 = 24 * 3600;
const FALLBACK_PORT: u16 = 51403;
const CHAT_SOURCE: &str = "mortis-chat";
const CHAT_KV_DIR: &str = "mortis-chat";
const CHAT_OUTBOX_DIR: &str = "mortis-outbox";

#[derive(Clone, Debug, Deserialize, Serialize)]
struct ChatRoute {
    name: String,
    platform: String,
    scope: String,
    id: String,
    #[serde(default)]
    message_id: String,
    #[serde(default)]
    task_id: String,
    #[serde(default)]
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct WhitelistEntry {
    #[serde(default)]
    platform: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    id: String,
}

#[derive(Debug, Deserialize)]
struct WhitelistFile {
    #[serde(default)]
    allow: Vec<WhitelistEntry>,
}

#[derive(Debug, Deserialize)]
struct ReplyFrame {
    task_id: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    error: String,
    // smsg 链元数据（bridge 写入 outbox）；普通 done 帧这些字段为空。
    #[serde(default, rename = "type")]
    frame_type: String,
    #[serde(default)]
    from: String,
    #[serde(default)]
    botid: String,
    #[serde(default)]
    platform: String,
    #[serde(default)]
    msg: String,
    #[serde(default)]
    smsg: String,
}

/// 在独立线程起 sink WS client；tba sub 退出时由 alive 通知收尾。
pub fn spawn(store: Store, alive: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                eprintln!("… mortis sink：tokio runtime 建失败：{e}");
                return;
            }
        };
        rt.block_on(run(store, alive));
    });
}

/// WMI 找 mortis-memory.exe 的 exe 目录，读同目录 config/settings.json 的 ws_port；
/// 命令行不带端口，HTTP /status 的 ws_port 是常量，均不作准。
pub(crate) fn discover_ws_port() -> u16 {
    let mut cmd = std::process::Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "(Get-CimInstance Win32_Process -Filter \"Name='mortis-memory.exe'\").ExecutablePath",
    ]);
    crate::proc::hide(&mut cmd);
    if let Ok(out) = cmd.output() {
        if out.status.success() {
            let raw = String::from_utf8_lossy(&out.stdout);
            if let Some(exe) = raw.lines().map(str::trim).find(|s| !s.is_empty()) {
                if let Some(dir) = std::path::Path::new(exe).parent() {
                    let path = dir.join("config").join("settings.json");
                    if let Ok(text) = std::fs::read_to_string(path) {
                        if let Ok(v) = serde_json::from_str::<Value>(&text) {
                            if let Some(p) = v.get("ws_port").and_then(Value::as_u64) {
                                if p >= 1 && p <= u16::MAX as u64 {
                                    return p as u16;
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    FALLBACK_PORT
}

fn seen_path(store: &Store) -> std::path::PathBuf {
    store.root.join("mortis-seen.json")
}

/// 持久化 task_id -> 完成时间戳，重连/重启都不重复派同一条。
fn load_seen(store: &Store) -> HashMap<String, i64> {
    let now = chrono::Utc::now().timestamp();
    let mut out: HashMap<String, i64> = std::fs::read_to_string(seen_path(store))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    out.retain(|_, ts| now - *ts < SEEN_TTL_SECS);
    out
}

fn save_seen(store: &Store, seen: &HashMap<String, i64>) {
    let tmp = seen_path(store).with_extension("json.tmp");
    if serde_json::to_string(seen)
        .ok()
        .and_then(|s| std::fs::write(&tmp, s).ok())
        .is_some()
    {
        let _ = std::fs::rename(&tmp, seen_path(store));
    }
}

fn safe_segment(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    if out.is_empty() { "unknown".into() } else { out }
}

fn canonical_platform(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        // Koishi 的 QQ 适配器实际报 llonebot/onebot，统一归到 qq。
        "qq" | "llonebot" | "onebot" | "cqhttp" => Some("qq"),
        "tg" | "telegram" => Some("tg"),
        "discord" => Some("discord"),
        _ => None,
    }
}

fn safe_chat_segment(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect();
    out.trim_matches('-').to_string()
}

fn chat_name(platform: &str, id: &str) -> Result<String, String> {
    let name = format!("{}-{}", platform, safe_chat_segment(id));
    let chars: Vec<char> = name.chars().collect();
    if chars.len() > 32 || !matches!(chars.first(), Some(c) if c.is_ascii_lowercase())
        || !chars.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-')
    {
        return Err(format!("聊天代理名非法或超过 32 字符: {name}"));
    }
    Ok(name)
}

fn chat_kv_dir() -> PathBuf {
    crate::config::data_dir().join(CHAT_KV_DIR)
}

fn chat_outbox_dir() -> PathBuf {
    crate::config::data_dir().join(CHAT_OUTBOX_DIR)
}

fn route_path(name: &str) -> PathBuf {
    chat_kv_dir().join(format!("{}.json", safe_segment(name)))
}

fn load_route(name: &str) -> Option<ChatRoute> {
    fs::read_to_string(route_path(name))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
}

fn save_route(route: &ChatRoute) -> Result<(), String> {
    fs::create_dir_all(chat_kv_dir()).map_err(|e| format!("建 mortis-chat 目录失败: {e}"))?;
    let tmp = route_path(&route.name).with_extension("json.tmp");
    let text = serde_json::to_string(route).map_err(|e| e.to_string())?;
    fs::write(&tmp, text).map_err(|e| e.to_string())?;
    fs::rename(&tmp, route_path(&route.name)).map_err(|e| e.to_string())
}

/// 本地二次白名单：文件不存在/无法解析=沿用 mortis-memory 已放行的结果；
/// 文件存在且有 allow 条目时，只放行精确匹配（id="*" 表示该平台/范围全放）。
fn local_whitelist_allows(platform: &str, scope: &str, id: &str) -> bool {
    let path = crate::config::data_dir().join("mortis-chat-whitelist.json");
    let Ok(raw) = fs::read_to_string(path) else { return true };
    let Ok(file) = serde_json::from_str::<WhitelistFile>(&raw) else { return true };
    if file.allow.is_empty() { return true }
    file.allow.iter().any(|e| {
        canonical_platform(&e.platform) == Some(platform)
            && e.scope.trim().to_ascii_lowercase() == scope
            && (e.id.trim() == "*" || e.id.trim() == id)
    })
}

fn extract_chat_id(msg: &Value, scope: &str) -> String {
    let key = if scope == "group" { "group_id" } else { "user_id" };
    msg.get(key).and_then(Value::as_str).unwrap_or("").trim().to_string()
}

fn history_text(payload: &Value) -> String {
    let Some(items) = payload.get("history").and_then(Value::as_array) else { return String::new() };
    items.iter().filter_map(|v| {
        let role = v.get("role").and_then(Value::as_str).unwrap_or("user");
        let text = v.get("text").and_then(Value::as_str).unwrap_or("").trim();
        if text.is_empty() { None } else { Some(format!("{role}: {text}")) }
    }).collect::<Vec<_>>().join("
")
}

async fn send_done<S>(sink: &mut S, task_id: &str, text: &str, error: &str)
where
    S: SinkExt<Message> + Unpin,
{
    let done = json!({
        "v": 2,
        "type": "done",
        "task_id": task_id,
        "text": text,
        "error": error,
    });
    if sink.send(Message::Text(done.to_string().into())).await.is_err() {
        eprintln!("… mortis sink：done 回帧失败 task {task_id}");
    }
}

/// smsg 帧：与 bridge 收到的 smsg(from,botid,msg) 同形，额外带 task_id 让
/// mortis-memory 找回原始消息上下文。msg/媒体标记不做任何改写。
fn smsg_frame(task_id: &str, from: &str, botid: &str, platform: &str, msg: &str, canonical: &str) -> Value {
    json!({
        "v": 2,
        "type": "smsg",
        "task_id": task_id,
        "from": from,
        "botid": botid,
        "platform": platform,
        "msg": msg,
        "smsg": if canonical.is_empty() { format!("smsg({from},{botid},{msg})") } else { canonical.to_string() },
    })
}

async fn send_smsg<S>(sink: &mut S, task_id: &str, from: &str, botid: &str, platform: &str, msg: &str, canonical: &str)
where
    S: SinkExt<Message> + Unpin,
{
    let frame = smsg_frame(task_id, from, botid, platform, msg, canonical);
    if sink.send(Message::Text(frame.to_string().into())).await.is_err() {
        eprintln!("… mortis sink：smsg 回帧失败 task {task_id}");
    }
}

/// bridge 写入 final/smsg；这里在既有 WS 连接上按类型回 done 或 smsg，由 mortis-memory 转 Koishi reply。
async fn drain_outbox<S>(sink: &mut S)
where
    S: SinkExt<Message> + Unpin,
{
    let Ok(entries) = fs::read_dir(chat_outbox_dir()) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") { continue }
        let Ok(raw) = fs::read_to_string(&path) else { continue };
        let frame = match serde_json::from_str::<ReplyFrame>(&raw) {
            Ok(v) => v,
            Err(_) => { let _ = fs::remove_file(&path); continue }
        };
        if frame.task_id.trim().is_empty() { let _ = fs::remove_file(&path); continue }
        if frame.frame_type == "smsg" && !frame.from.is_empty() && !frame.botid.is_empty() && !frame.msg.is_empty() {
            // 媒体路径里的反斜杠与扩展名必须原样到 mortis-memory；不在本层解析。
            send_smsg(sink, &frame.task_id, &frame.from, &frame.botid, &frame.platform, &frame.msg, &frame.smsg).await;
        } else if frame.error.trim().is_empty() {
            send_done(sink, &frame.task_id, &frame.text, "").await;
        } else {
            send_done(sink, &frame.task_id, "", &frame.error).await;
        }
        let _ = fs::remove_file(&path);
    }
}

async fn run(store: Store, alive: Arc<AtomicBool>) {
    let mut seen = load_seen(&store);
    let mut backoff = 1u64;

    while alive.load(Ordering::Relaxed) {
        let port = discover_ws_port();
        let url = format!("ws://127.0.0.1:{port}/ws");
        match tokio_tungstenite::connect_async(&url).await {
            Ok((ws, _)) => {
                backoff = 1;
                eprintln!("… mortis sink：连上 {url}");
                let (mut sink, mut source) = ws.split();
                let hello = json!({
                    "v": 2,
                    "type": "hello",
                    "agent": "tba-sub-mortis",
                    "caps": ["reply", "summarize", "smsg"],
                });
                if sink
                    .send(Message::Text(hello.to_string().into()))
                    .await
                    .is_err()
                {
                    continue;
                }
                drain_outbox(&mut sink).await;
                let mut hb = interval(Duration::from_secs(HEARTBEAT_SECS));
                hb.tick().await; // interval 首帧立即到，先吃掉
                loop {
                    if !alive.load(Ordering::Relaxed) { break }
                    tokio::select! {
                        msg = source.next() => {
                            let msg = match msg {
                                Some(Ok(m)) => m,
                                Some(Err(e)) => { eprintln!("… mortis sink：WS 错误 {e}"); break }
                                None => break,
                            };
                            if let Ok(text) = msg.into_text() {
                                handle_frame(&store, &mut seen, &mut sink, &text).await;
                            }
                        }
                        _ = hb.tick() => {
                            let beat = json!({"v": 2, "type": "heartbeat", "ts": chrono::Utc::now().timestamp()});
                            if sink.send(Message::Text(beat.to_string().into())).await.is_err() {
                                break;
                            }
                        }
                        _ = sleep(Duration::from_millis(100)) => { drain_outbox(&mut sink).await }
                    }
                }
            }
            Err(e) => {
                eprintln!("… mortis sink：连 {url} 失败（下轮重连）: {e}");
            }
        }
        let delay = backoff.max(SCAN_SECS);
        sleep(Duration::from_secs(delay)).await;
        backoff = (backoff * 2).min(30);
    }
}

async fn handle_frame<S>(
    store: &Store,
    seen: &mut HashMap<String, i64>,
    sink: &mut S,
    text: &str,
) where
    S: SinkExt<Message> + Unpin,
{
    let frame: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(_) => return,
    };
    if frame.get("type").and_then(Value::as_str) != Some("task") { return }
    let task_id = match frame.get("task_id").and_then(Value::as_str) {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => return,
    };
    let payload = frame.get("payload").unwrap_or(&Value::Null);
    let body = extract_text(payload);
    let kind = frame.get("kind").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
    if is_mail_kind(Some(&kind)) {
        let now = chrono::Utc::now().timestamp();
        seen.retain(|_, ts| now - *ts < SEEN_TTL_SECS);
        if seen.contains_key(&task_id) {
            send_done(sink, &task_id, "", "").await;
            return;
        }
        seen.insert(task_id.clone(), now);
        save_seen(store, seen);
        let work_store = store.clone();
        let work_payload = payload.clone();
        let work_body = body.clone();
        let result = timeout(
            Duration::from_secs(TASK_TIMEOUT_SECS),
            async move { dispatch_mail_reply(&work_store, &work_payload, &work_body) },
        ).await;
        let (text_out, error_out) = match result {
            Ok(Ok(())) => (String::new(), String::new()),
            Ok(Err(e)) => (String::new(), e),
            Err(_) => (String::new(), format!("timeout after {TASK_TIMEOUT_SECS}s")),
        };
        send_done(sink, &task_id, &text_out, &error_out).await;
        return;
    }

    if kind == "reply" {
        handle_chat_task(store, seen, sink, &task_id, payload, &body).await;
    }
}

async fn handle_chat_task<S>(
    store: &Store,
    seen: &mut HashMap<String, i64>,
    sink: &mut S,
    task_id: &str,
    payload: &Value,
    body: &str,
) where
    S: SinkExt<Message> + Unpin,
{
    let msg = payload.get("message").unwrap_or(&Value::Null);
    let platform = match msg.get("platform").and_then(Value::as_str).and_then(canonical_platform) {
        Some(p) => p.to_string(),
        None => { send_done(sink, task_id, "", "unsupported platform").await; return }
    };
    let scope = msg.get("scope").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
    if scope != "group" && scope != "private" {
        send_done(sink, task_id, "", "unsupported scope").await;
        return;
    }
    let id = extract_chat_id(msg, &scope);
    if id.is_empty() {
        send_done(sink, task_id, "", "missing group/user id").await;
        return;
    }
    if !local_whitelist_allows(&platform, &scope, &id) {
        send_done(sink, task_id, "", "chat not whitelisted").await;
        return;
    }
    let name = match chat_name(&platform, &id) {
        Ok(v) => v,
        Err(e) => { send_done(sink, task_id, "", &e).await; return }
    };
    let message_id = msg.get("id").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if let Some(old) = load_route(&name) {
        if !message_id.is_empty() && old.message_id == message_id {
            eprintln!("… mortis sink：重复消息 {message_id} 跳过 {name}");
            return;
        }
    }

    let now = chrono::Utc::now().timestamp();
    seen.retain(|_, ts| now - *ts < SEEN_TTL_SECS);
    if seen.contains_key(task_id) { return }
    seen.insert(task_id.to_string(), now);
    save_seen(store, seen);

    let work_store = store.clone();
    let work_task = task_id.to_string();
    let work_payload = payload.clone();
    let work_body = body.to_string();
    let work_name = name.clone();
    let work_msg = msg.clone();
    let work_message_id = message_id.clone();
    let work_scope = scope.clone();
    let work_platform = platform.clone();
    let work_id = id.clone();
    let result = timeout(
        Duration::from_secs(TASK_TIMEOUT_SECS),
        async move {
            dispatch_chat_task(
                &work_store,
                &work_task,
                &work_payload,
                &work_body,
                &work_name,
                &work_platform,
                &work_scope,
                &work_id,
                &work_message_id,
                &work_msg,
            )
        },
    ).await;
    if let Err(e) = match result {
        Ok(v) => v,
        Err(_) => Err(format!("timeout after {TASK_TIMEOUT_SECS}s")),
    } {
        // 派活失败才立即 done(error)；成功时必须等子代理 final 通过 outbox 回写。
        send_done(sink, task_id, "", &e).await;
    }
}

fn is_mail_kind(kind: Option<&str>) -> bool {
    matches!(
        kind.unwrap_or("").to_ascii_lowercase().as_str(),
        "mail" | "mail_reply" | "mailreply"
    )
}

fn extract_text(payload: &Value) -> String {
    for key in ["text", "body", "content"] {
        if let Some(s) = payload.get(key).and_then(Value::as_str) {
            if !s.trim().is_empty() { return s.to_string() }
        }
    }
    if let Some(msg) = payload.get("message") {
        for key in ["text", "body", "content"] {
            if let Some(s) = msg.get(key).and_then(Value::as_str) {
                if !s.trim().is_empty() { return s.to_string() }
            }
        }
    }
    if let Some(items) = payload.get("messages").and_then(Value::as_array) {
        if let Some(last) = items.last() {
            for key in ["text", "body", "content"] {
                if let Some(s) = last.get(key).and_then(Value::as_str) {
                    if !s.trim().is_empty() { return s.to_string() }
                }
            }
        }
    }
    String::new()
}

/// 邮件帧只做 wake：按主题里的 [TB task_id] 唤醒原 ask 会话，不建 task / 不 dispatch_task / 不进 chat 路由。
fn dispatch_mail_reply(store: &Store, payload: &Value, body: &str) -> Result<(), String> {
    let subject = payload.get("subject").and_then(Value::as_str).unwrap_or("");
    let marker = crate::aggregator::extract_task_marker(subject, body)
        .ok_or_else(|| "邮件回复缺少 [TB task_id] marker".to_string())?;
    let task_id = crate::aggregator::task_id_from_marker(&marker).to_string();
    let raw = format!("（邮件回复）\n\n{body}");
    let action = crate::ops::parse_reply(&raw).0.event_tag();
    crate::ops::write_wake_request(&store.root, &task_id, &raw, &action);
    Ok(())
}

/// 聊天 brief 构造器：persona 必须落在“## 任务正文”之后，bridge compactBrief 才能保住。
fn build_chat_brief(
    name: &str,
    platform: &str,
    scope: &str,
    id: &str,
    task_id: &str,
    message_id: &str,
    from: &str,
    botid: &str,
    who: &str,
    body: &str,
    persona: &str,
    history: &str,
) -> String {
    let persona = persona.trim();
    let history = history.trim();
    let persona_block = if persona.is_empty() {
        String::new()
    } else {
        format!("\n\n## 角色设定（mortis persona.lua system_prompt）\n{persona}")
    };
    let history_block = if history.is_empty() {
        String::new()
    } else {
        format!("\n\n## 最近聊天记录\n{history}")
    };
    format!(
        "===== Koishi 聊天代理简报（自包含）=====\n代理名称: {name}\n平台: {platform}\n范围: {scope}\n会话ID: {id}\n来源(from): {from}\nbotid: {botid}\nmortis task_id: {task_id}\nKoishi 消息ID: {message_id}\n\n## 任务正文\n[{platform}/{scope} {who}] {body}{persona_block}{history_block}\n\n## 聊天回复规则\n必须按上面的“角色设定（mortis persona.lua）”做人设；只收发 Koishi 消息，不建 Teambition 任务、不调 tba task/done/close/report 命令。最终答复必须以 smsg({from},{botid},消息正文) 输出；不得把最后一句当答复、不得向 lead 汇报。媒体标记原样写在 msg 里：[pic=<hash>.<jpg/png/gif>]、[video=<name>]、[audio=<name>]，目录统一 C:\\Users\\user\\tba\\pic\\。bridge 会把整条 smsg 原样发给 mortis-memory。\n"
    )
}

/// Koishi 聊天代理：名字 <平台>-<号>，brief/KV 独立；final 由 bridge 写 outbox 回 IM。
#[allow(clippy::too_many_arguments)]
fn dispatch_chat_task(
    store: &Store,
    task_id: &str,
    payload: &Value,
    body: &str,
    name: &str,
    platform: &str,
    scope: &str,
    id: &str,
    message_id: &str,
    msg: &Value,
) -> Result<(), String> {
    let route = ChatRoute {
        name: name.to_string(),
        platform: platform.to_string(),
        scope: scope.to_string(),
        id: id.to_string(),
        message_id: message_id.to_string(),
        task_id: task_id.to_string(),
        updated_at: chrono::Utc::now().to_rfc3339(),
    };
    save_route(&route)?;

    let who = msg.get("user_name").and_then(Value::as_str).unwrap_or("用户");
    // from/botid 必须随简报注入子代理：from 是群/用户来源，botid 是 "<platform>:<selfId>"。
    let from = msg.get("from").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let from = if from.is_empty() { id.to_string() } else { from };
    let self_id = msg.get("self_id").and_then(Value::as_str).unwrap_or("").trim();
    let botid = if self_id.is_empty() {
        platform.to_string()
    } else if self_id.contains(':') {
        self_id.to_string()
    } else {
        format!("{platform}:{self_id}")
    };
    let persona = payload.get("persona").and_then(Value::as_str).unwrap_or("").trim();
    let history = history_text(payload);
    let brief = build_chat_brief(
        name, platform, scope, id, task_id, message_id, &from, &botid, who, body, persona, &history,
    );
    let brief_path = crate::ops::write_local_brief(task_id, &brief)?;
    let session_id = std::env::var("DSH_SESSION_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "缺少 DSH_SESSION_ID，mortis chat wake 未发".to_string())?;
    crate::ops::post_mortis_wake(&store.root, &session_id, task_id, name, &brief_path, body, CHAT_SOURCE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_brief_keeps_mortis_persona_in_injected_body() {
        let brief = build_chat_brief(
            "qq-1081241203", "qq", "group", "1081241203", "task-1", "m-1",
            "1081241203", "qq:9001", "RR", "nihao", "你是 mortis。简洁准确。", "user: 你好",
        );
        assert!(brief.contains("## 任务正文"));
        assert!(brief.contains("## 角色设定（mortis persona.lua system_prompt）"));
        assert!(brief.contains("你是 mortis。简洁准确。"));
        assert!(brief.contains("## 最近聊天记录"));
        assert!(brief.contains("来源(from): 1081241203"));
        assert!(brief.contains("botid: qq:9001"));
        assert!(brief.contains("smsg(1081241203,qq:9001,消息正文)"));
        assert!(!brief.contains("把最终答复当末句"));
    }

    #[test]
    fn smsg_frame_keeps_media_markers_verbatim() {
        let msg = "hi [pic=C:\\Users\\user\\tba\\pic\\a1.jpg] [video=C:\\Users\\user\\tba\\pic\\clip] [audio=C:\\Users\\user\\tba\\pic\\voice]";
        let frame = smsg_frame("task-1", "1081241203", "qq:9001", "qq", msg, "");
        assert_eq!(frame["type"], "smsg");
        assert_eq!(frame["from"], "1081241203");
        assert_eq!(frame["botid"], "qq:9001");
        assert_eq!(frame["platform"], "qq");
        assert_eq!(frame["msg"], msg);
        assert_eq!(frame["smsg"], format!("smsg(1081241203,qq:9001,{msg})"));
        assert!(frame["msg"].as_str().unwrap().contains("[video=C:\\Users\\user\\tba\\pic\\clip]"));
    }

    #[test]
    fn extract_text_prefers_text_then_message_then_last() {
        let p = json!({"text":"a"});
        assert_eq!(extract_text(&p), "a");
        let p = json!({"body":"mail-body"});
        assert_eq!(extract_text(&p), "mail-body");
        let p = json!({"message":{"text":"b"}});
        assert_eq!(extract_text(&p), "b");
        let p = json!({"messages":[{"text":"c"},{"text":"d"}]});
        assert_eq!(extract_text(&p), "d");
    }

    #[test]
    fn only_mail_kinds_are_dispatched() {
        assert!(is_mail_kind(Some("mail")));
        assert!(is_mail_kind(Some("mail_reply")));
        assert!(is_mail_kind(Some("MailReply")));
        assert!(!is_mail_kind(Some("reply")));
        assert!(!is_mail_kind(Some("summarize")));
        assert!(!is_mail_kind(None));
    }

    #[test]
    fn chat_name_uses_platform_and_id_without_a_n() {
        assert_eq!(chat_name("qq", "123456").unwrap(), "qq-123456");
        assert_eq!(chat_name("tg", "999001").unwrap(), "tg-999001");
        assert_eq!(chat_name("discord", "123456789012345678").unwrap(), "discord-123456789012345678");
        assert_eq!(chat_name("qq", "a/b").unwrap(), "qq-a-b");
        assert!(chat_name("qq", &"9".repeat(40)).is_err());
    }

    #[test]
    fn platform_aliases() {
        assert_eq!(canonical_platform("QQ"), Some("qq"));
        assert_eq!(canonical_platform("llonebot"), Some("qq"));
        assert_eq!(canonical_platform("onebot"), Some("qq"));
        assert_eq!(canonical_platform("telegram"), Some("tg"));
        assert_eq!(canonical_platform("TG"), Some("tg"));
        assert_eq!(canonical_platform("discord"), Some("discord"));
        assert_eq!(canonical_platform("wechat"), None);
    }
}
