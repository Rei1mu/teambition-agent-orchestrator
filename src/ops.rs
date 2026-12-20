use crate::config::*;
use crate::store::{Claim, Store, TagBinding};
use crate::tb::Tb;
use crate::tools::*;
use serde_json::json;

// lead 状态机说明：文案与测试共用同一份口径。
pub(crate) const LEAD_STATE_RULE: &str = "lead: 任务状态：lead start/sub 自动建为进行中；普通 ask -q 进待回复；ask --done 收尾提问进已解决；回 1 整批转已完成。已解决任务仍可继续回复：先 reply + events 读回原话，再判断后续。";

// agent 可见的任务引用：一律给 Teambition task_id，不给内部 claim_id。
#[derive(Debug, Clone, PartialEq)]
pub struct TaskRef {
    pub task_id: String,
    pub title: String,
    pub project_id: String,
    // 实际使用的 aN：fresh 护栏跳号后可能与调用方传入的 tag 不同。
    pub tag: String,
}

// 「未完成」列表项。note 来自备注，title 来自 Teambition content（不是 note）。
#[derive(Debug, Clone, PartialEq)]
pub struct UnfinishedTask {
    pub id: String,
    pub title: String,
    pub note: String,
}

// 子代理标签：字面 aN（a1/a2/…）和老写法 agent-N 都认。
// N 限 1~3 位数字，避免把普通英文单词（agent、abc）误当标签。
pub(crate) fn is_agent_tag(tag: &str) -> bool {
    let t = tag.trim();
    if let Some(rest) = t.strip_prefix("agent-") {
        return !rest.is_empty() && rest.len() <= 3 && rest.chars().all(|c| c.is_ascii_digit());
    }
    if let Some(rest) = t.strip_prefix('a') {
        return !rest.is_empty() && rest.len() <= 3 && rest.chars().all(|c| c.is_ascii_digit());
    }
    false
}

/// 会话 id 归一化：DSH 有的带 `session-` 前缀，有的不带，比较前统一去掉。
pub(crate) fn normalize_session_id(sid: &str) -> &str {
    let s = sid.trim();
    s.strip_prefix("session-").unwrap_or(s).trim()
}

/// 子会话是否仍可能活着：投影缓存最近 24h 有更新就认为活着，prune 时宁可保留。
fn child_session_recent(sid: &str) -> bool {
    let sid = sid.trim();
    if sid.is_empty() {
        return false;
    }
    let mut dir = std::env::var("DSH_PROFILE_DIR")
        .map(std::path::PathBuf::from)
        .ok()
        .or_else(|| {
            std::env::var("USERPROFILE")
                .or_else(|_| std::env::var("HOME"))
                .ok()
                .map(|h| std::path::PathBuf::from(h).join(".dsh"))
        })
        .unwrap_or_default();
    if dir.as_os_str().is_empty() {
        return false;
    }
    let sessions = loop {
        let candidate = dir.join("storages").join("session_projcache").join("sessions");
        if candidate.is_dir() {
            break candidate;
        }
        let Some(parent) = dir.parent().map(|p| p.to_path_buf()) else { break dir };
        if parent == dir {
            break dir;
        }
        dir = parent;
    };
    let bare = normalize_session_id(sid);
    for name in [
        format!("{sid}.json"),
        format!("session-{bare}.json"),
        format!("{bare}.json"),
    ] {
        let path = sessions.join(name);
        if let Ok(st) = std::fs::metadata(&path) {
            if let Ok(modified) = st.modified() {
                let age = std::time::SystemTime::now()
                    .duration_since(modified)
                    .unwrap_or_default()
                    .as_secs() as i64;
                return age < 86_400;
            }
        }
    }
    false
}

// 从标题的 `aN:` / `agent-N:` 前缀里取标签；不认其它前缀（如 lead:）。
pub(crate) fn tag_prefix_of_title(title: &str) -> Option<&str> {
    let (head, _) = title.split_once(':')?;
    if is_agent_tag(head) { Some(head) } else { None }
}

// skill / mem 是用途状态，不是待办任务；列表类查询统一剔掉。
pub(crate) fn is_special_state(name: &str) -> bool {
    name == SKILL_STATE || name == MEMORY_STATE
}


// 高层业务操作。CLI / MCP / UI 三处共用。

// tba <-> DSH 唤醒桥：HTTP POST 到 dsh-tba-bridge 的 /tba-bridge/wake。
// sessionId 优先读 task-state.json[task_id].session（ask 落盘），再兼容旧 waits/<id>.session，最后回退 DSH_SESSION_ID。
// 失败只打印；调用点负责决定是否重试。
pub fn write_wake_request(root: &std::path::Path, task_id: &str, raw: &str, action: &str) {
    if let Err(e) = post_wake_request(root, task_id, raw, action, "reply", None) {
        eprintln!("wake: HTTP 唤醒失败（{e}）");
    }
}

pub(crate) fn bridge_token(root: &std::path::Path) -> Option<String> {
    if let Ok(t) = std::env::var("TBA_BRIDGE_TOKEN") {
        let t = t.trim().to_string();
        if !t.is_empty() { return Some(t) }
    }
    std::fs::read_to_string(root.join("_bridge-token")).ok()
        .map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// sub 启动兜底：env 没带 DSH_SESSION_ID 时，按工作区 cwd 问 bridge 当前 listener 的 session id。
/// 只走 loopback + token，不带任务状态；失败留给调用方报错，绝不回退 unknown。
pub fn bridge_session_id(root: &std::path::Path, cwd: &str) -> Result<String, String> {
    let token = bridge_token(root).ok_or("缺少 bridge token")?;
    let base = std::env::var("DSH_WEB_URL").map_err(|_| "缺少 DSH_WEB_URL".to_string())?;
    let base = base.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(&format!("{base}/tba-bridge/session"))
        .map_err(|e| format!("DSH_WEB_URL 非法: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") { return Err("DSH_WEB_URL 必须是 http(s)".into()) }
    let host = url.host_str().ok_or("DSH_WEB_URL 缺 host")?;
    if !(host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost")) {
        return Err("DSH_WEB_URL 非 loopback，拒绝取 sessionId".into())
    }
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(2))
        .build().map_err(|e| e.to_string())?;
    let resp = client.get(url)
        .header("x-tba-bridge-token", token)
        .header("x-tba-workdir", cwd)
        .send().map_err(|e| e.to_string())?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() { return Err(format!("HTTP {status}: {}", body.trim())) }
    let v: serde_json::Value = serde_json::from_str(&body)
        .map_err(|e| format!("bridge 响应非法 JSON: {e}"))?;
    let sid = v.get("sessionId").and_then(|x| x.as_str()).map(str::trim)
        .filter(|s| !s.is_empty()).ok_or("bridge 未返回 sessionId")?;
    Ok(sid.to_string())
}

fn wake_session_id(root: &std::path::Path, task_id: &str) -> Option<String> {
    let store = Store { root: root.to_path_buf() };
    if let Some(s) = store.task_state(task_id).map(|s| s.session).filter(|s| !s.is_empty()) {
        return Some(s)
    }
    // 旧会话留下的 waits/<id>.session 只读兼容；新写入统一进 task-state.json。
    let from_file = std::fs::read_to_string(root.join("waits").join(format!("{task_id}.session")))
        .ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    from_file.or_else(|| std::env::var("DSH_SESSION_ID").ok()
        .map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
}

// role 从任务标题前缀推：lead: / aN:（agent-N 也认），取不到留空。
fn wake_role(root: &std::path::Path, task_id: &str) -> String {
    let store = Store { root: root.to_path_buf() };
    let title = store.get_claim(task_id).map(|c| c.task_name).unwrap_or_default();
    let head = title.split_once(':').map(|(h, _)| h.trim()).unwrap_or("");
    if head == "lead" { return "lead".to_string() }
    if is_agent_tag(head) { return head.to_string() }
    String::new()
}

// 谁在 ask：标题/tag 给 aN，session 与 tag-map 的 owner/child 绑定区分 lead 与子代理。
fn ask_by_for(store: &Store, claim: &Claim, session_id: &str) -> String {
    if claim.task_name.starts_with("lead:") { return "lead".to_string() }
    let tag = tag_prefix_of_title(&claim.task_name).map(str::to_string).or_else(|| {
        let stored = store.task_state(&claim.task_id).map(|s| s.tag).unwrap_or_default();
        if is_agent_tag(&stored) { Some(stored) } else { None }
    });
    let Some(tag) = tag else { return "lead".to_string() };
    // 按 task 自己的绑定判角色，不按调用时当前会话查全局 aN。
    let binding = store
        .tag_binding_for_task(&claim.task_id)
        .map(|(_, b)| b)
        .or_else(|| store.tag_binding_for_session(&tag, session_id));
    if let Some(binding) = binding {
        if !binding.child_session_id.is_empty() && binding.child_session_id == session_id {
            return format!("subagent:{tag}");
        }
        if !binding.session_id.is_empty() && binding.session_id == session_id {
            return "lead".to_string();
        }
        if !binding.session_id.is_empty() {
            return format!("subagent:{tag}");
        }
    }
    format!("subagent:{tag}")
}

// payload 构造单独抽出，单测能直接断言字段名（尤其 taskId / role 取代 claimId）。
fn wake_payload(
    session_id: &str,
    root: &std::path::Path,
    task_id: &str,
    raw: &str,
    action: &str,
    kind: &str,
    dispatch_path: Option<&str>,
) -> serde_json::Value {
    let cleaned = strip_reply_noise(&raw.replace("（邮件回复）", ""));
    // ask -q 投递到 print 会话：问题可能多行带选项，必须整段送达，
    // 不能像回复那样只取首行摘要（mortis-task kind 的 wakeText 直接用 text）。
    let text = if action == "ask" { cleaned.clone() } else { crate::events::summary(&cleaned, 120) };
    let store = Store { root: root.to_path_buf() };
    let ask_by = store.task_state(task_id).map(|s| s.ask_by).unwrap_or_default();
    let mut payload = serde_json::json!({
        "sessionId": session_id,
        "text": text,
        "raw": raw,
        "ts": chrono::Local::now().to_rfc3339(),
        "action": action,
        "kind": kind,
        "taskId": task_id,
        "role": wake_role(root, task_id),
        "askBy": ask_by,
    });
    if let Some(p) = dispatch_path { payload["dispatchPath"] = serde_json::json!(p) }
    payload
}

pub fn post_wake_request(
    root: &std::path::Path,
    task_id: &str,
    raw: &str,
    action: &str,
    kind: &str,
    dispatch_path: Option<&str>,
) -> Result<(), String> {
    // 回 1（fin）：tba 已 finish 收尾，别白唤醒一轮。保持早退在解析 session 前。
    if action == "fin" { return Ok(()) }
    let session_id = wake_session_id(root, task_id).ok_or("缺少 sessionId")?;
    post_wake_request_to_session(root, &session_id, task_id, raw, action, kind, dispatch_path)
}

/// 同 post_wake_request，但 sessionId 由调用方给定（claim-free 的 aN owner session）。
/// 仍走同一条 /tba-bridge/wake；fin 早退保留，调用方可用 child-reply 这类 action 绕开。
pub fn post_wake_request_to_session(
    root: &std::path::Path,
    session_id: &str,
    task_id: &str,
    raw: &str,
    action: &str,
    kind: &str,
    dispatch_path: Option<&str>,
) -> Result<(), String> {
    if action == "fin" { return Ok(()) }
    let token = bridge_token(root).ok_or("缺少 bridge token")?;
    if session_id.trim().is_empty() { return Err("缺少 sessionId".into()) }
    let base = std::env::var("DSH_WEB_URL").map_err(|_| "缺少 DSH_WEB_URL".to_string())?;
    let base = base.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(&format!("{base}/tba-bridge/wake"))
        .map_err(|e| format!("DSH_WEB_URL 非法: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") { return Err("DSH_WEB_URL 必须是 http(s)".into()) }
    let host = url.host_str().ok_or("DSH_WEB_URL 缺 host")?;
    let loopback = host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost");
    if !loopback { return Err("DSH_WEB_URL 非 loopback，拒绝 POST wake".into()) }
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(2))
        .build().map_err(|e| e.to_string())?;
    let mut payload = wake_payload(session_id.trim(), root, task_id, raw, action, kind, dispatch_path);
    // 终答/子任务回灌必须唤醒 task 所属会话；目标丢失时绝不回退到任意活跃 root。
    if action == "child-reply" || kind == "subagent-final" {
        payload["strictSession"] = serde_json::json!(true);
    }
    let resp = client.post(url)
        .header("x-tba-bridge-token", token)
        .json(&payload)
        .send().map_err(|e| e.to_string())?;
    if !resp.status().is_success() { return Err(format!("HTTP {}", resp.status())) }
    Ok(())
}

/// mortis sink 专用 wake：在标准 payload 上补 briefPath/localId/source，
/// bridge 据此读本地 brief 并派任务外 subagent（不走普通 reply 唤醒）。
pub fn post_mortis_wake(
    root: &std::path::Path,
    session_id: &str,
    local_id: &str,
    tag: &str,
    brief_path: &std::path::Path,
    raw: &str,
    source: &str,
) -> Result<(), String> {
    let token = bridge_token(root).ok_or("缺少 bridge token")?;
    if session_id.trim().is_empty() { return Err("缺少 sessionId".into()) }
    let base = std::env::var("DSH_WEB_URL").map_err(|_| "缺少 DSH_WEB_URL".to_string())?;
    let base = base.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(&format!("{base}/tba-bridge/wake"))
        .map_err(|e| format!("DSH_WEB_URL 非法: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") { return Err("DSH_WEB_URL 必须是 http(s)".into()) }
    let host = url.host_str().ok_or("DSH_WEB_URL 缺 host")?;
    if !(host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost")) {
        return Err("DSH_WEB_URL 非 loopback，拒绝 POST wake".into())
    }
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(2))
        .build().map_err(|e| e.to_string())?;
    let mut payload = wake_payload(
        session_id.trim(), root, local_id, raw, "mortis-task", "mortis-task", None,
    );
    payload["briefPath"] = serde_json::json!(brief_path.to_string_lossy());
    payload["localId"] = serde_json::json!(local_id);
    payload["tag"] = serde_json::json!(tag.trim());
    payload["source"] = serde_json::json!(source.trim());
    let resp = client.post(url)
        .header("x-tba-bridge-token", token)
        .json(&payload)
        .send().map_err(|e| e.to_string())?;
    if !resp.status().is_success() { return Err(format!("HTTP {}", resp.status())) }
    Ok(())
}

/// aN 评论回复回灌父 lead。tag-map 的 session_id 是 owner/lead 会话，首选直接 POST；
/// 老数据没有 owner session 时退回 task-state.parent 指向的 lead task。
/// action 固定 child-reply：用户回 1 时也要让 lead 看到，不能被 fin 早退吞掉。
pub fn notify_child_reply_to_lead(store: &Store, tag: &str, binding: &TagBinding, reply: &str) {
    let raw = format!("（子任务 {} 回复）{}", tag.trim(), reply.trim());
    let owner = binding.session_id.trim();
    if !owner.is_empty() {
        match post_wake_request_to_session(
            &store.root, owner, &binding.task_id, &raw, "child-reply", "reply", None,
        ) {
            Ok(()) => return,
            Err(e) => eprintln!("… 子任务 {tag} 回灌 lead（owner session）失败: {e}"),
        }
    }
    let parent = store
        .task_state(&binding.task_id)
        .map(|s| s.parent.trim().to_string())
        .filter(|p| !p.is_empty());
    if let Some(parent_id) = parent {
        if let Err(e) = post_wake_request(
            &store.root, &parent_id, &raw, "child-reply", "reply", None,
        ) {
            eprintln!("… 子任务 {tag} 回灌 lead（父任务 {parent_id}）失败: {e}");
        }
    } else {
        eprintln!("… 子任务 {tag} 回灌 lead 跳过：tag-map 无 owner session 且 task-state 无 parent");
    }
}

// 原子派活 payload：bridge 按 taskId 读本地 brief，不再从 payload 传简报正文，
// 避免大简报和 HTTP body 限制互相打架。tag 只用于 subagent name / 回执日志。
fn dispatch_payload(session_id: &str, tag: &str, task_id: &str, title: &str) -> serde_json::Value {
    serde_json::json!({
        "sessionId": session_id,
        "tag": tag.trim(),
        "taskId": task_id,
        "title": title,
    })
}

/// 建任务成功后请求 bridge 直接激活 subagent；DISPATCH 行仍由 CLI 打印做日志回执。
/// 失败只返回 Err 给调用方告警：任务已建、brief 已落盘，lead 仍可手动补派。
pub fn post_dispatch_request(
    root: &std::path::Path,
    tag: &str,
    task_id: &str,
    title: &str,
) -> Result<String, String> {
    post_dispatch_request_for_session(root, tag, task_id, title, None)
}

/// 同 post_dispatch_request，但 sessionId 可由派活请求显式透传。
/// tba_dispatch 经 listener 控制端点建任务时，目标会话是「发起派活的 lead」，
/// 不能读 listener 自己的 DSH_SESSION_ID，否则任务会被激活到别的会话。
/// 老调用没带 sid 时仍回退 env，保持兼容。
pub fn post_dispatch_request_for_session(
    root: &std::path::Path,
    tag: &str,
    task_id: &str,
    title: &str,
    session_override: Option<&str>,
) -> Result<String, String> {
    let token = bridge_token(root).ok_or("缺少 bridge token")?;
    let session_id = dispatch_session_id(session_override);
    if session_id.is_empty() {
        return Err("缺少 DSH_SESSION_ID（要在 DSH 会话里派活）".to_string());
    }
    let base = std::env::var("DSH_WEB_URL").map_err(|_| "缺少 DSH_WEB_URL".to_string())?;
    let base = base.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(&format!("{base}/tba-bridge/dispatch"))
        .map_err(|e| format!("DSH_WEB_URL 非法: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") { return Err("DSH_WEB_URL 必须是 http(s)".into()) }
    let host = url.host_str().ok_or("DSH_WEB_URL 缺 host")?;
    if !(host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost")) {
        return Err("DSH_WEB_URL 非 loopback，拒绝 POST dispatch".into())
    }
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(10))
        .build().map_err(|e| e.to_string())?;
    let payload = dispatch_payload(&session_id, tag, task_id, title);
    let resp = client.post(url)
        .header("x-tba-bridge-token", token)
        .json(&payload)
        .send().map_err(|e| e.to_string())?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() { return Err(format!("HTTP {status}: {}", body.trim())) }
    Ok(body)
}

/// 请求 DSH bridge 清空当前 lead 会话上下文。只走 loopback + token，不带任务状态。
pub fn post_clear_request(root: &std::path::Path) -> Result<(), String> {
    let token = bridge_token(root).ok_or("缺少 bridge token")?;
    let session_id = std::env::var("DSH_SESSION_ID")
        .ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        .ok_or("缺少 DSH_SESSION_ID（要在 DSH 会话里跑）")?;
    let base = std::env::var("DSH_WEB_URL").map_err(|_| "缺少 DSH_WEB_URL".to_string())?;
    let base = base.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(&format!("{base}/tba-bridge/clear"))
        .map_err(|e| format!("DSH_WEB_URL 非法: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") { return Err("DSH_WEB_URL 必须是 http(s)".into()) }
    let host = url.host_str().ok_or("DSH_WEB_URL 缺 host")?;
    if !(host == "127.0.0.1" || host == "::1" || host.eq_ignore_ascii_case("localhost")) {
        return Err("DSH_WEB_URL 非 loopback，拒绝 POST clear".into())
    }
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(5))
        .build().map_err(|e| e.to_string())?;
    let payload = serde_json::json!({ "sessionId": session_id });
    let resp = client.post(url)
        .header("x-tba-bridge-token", token)
        .json(&payload)
        .send().map_err(|e| e.to_string())?;
    if !resp.status().is_success() { return Err(format!("HTTP {}", resp.status())) }
    Ok(())
}

// 工作流状态的 kind 三态（Teambition）：start=开始 / unset=进行中 / end=结束。
// 只有 kind=end 的任务才算「已完成」(isDone=true)。按 TBHub 的阶段名固定分配：
//   未完成=start（新任务落这里）、进行中/待回复/已解决=unset、已完成=end。
// 已解决必须是 unset（进行态）：Teambition 不让孩子任务挂在 end（已结束）祖先下面，
// 设成 end 会让「已解决任务继续回复后再派子任务」被服务端拒。改成 unset 后父任务仍可挂子任务。
//   skill/mem 是用途标记，但归为 end（结束态）——用户 2026-11 要求，
//   代价是这两类任务 isDone=true、会计入完成率（已知并接受）。
// 约束：一个任务流只能有一个 start，若已被别的状态占用，未完成退化为 unset。
fn stage_kind(name: &str, has_start: bool) -> &'static str {
    match name {
        STAGE_TODO => {
            if has_start {
                "unset"
            } else {
                "start"
            }
        }
        // 待回复 = 球在用户那；已解决 = 等用户回 1 确认，仍算进行态。
        // 用 end 会被算成「已完成」且挡住子任务挂载，必须 unset。
        STAGE_DOING | STAGE_WAIT | STAGE_DONE => "unset",
        SKILL_STATE | MEMORY_STATE => "end",
        _ => "end",
    }
}

// 已存在的阶段该不该就地改 kind。Some 表示要改。
// 现有 start 一律不动：任务流只能有一个 start，改掉它比留着更危险。
// ALL_STAGES 之外的状态（skill/mem/setting）不进对账，交给 ensure_state 各自管。
fn stage_kind_change(name: &str, current_kind: &str, has_start: bool) -> Option<String> {
    if !ALL_STAGES.contains(&name) {
        return None;
    }
    let want = stage_kind(name, has_start);
    if current_kind == want || current_kind == "start" {
        None
    } else {
        Some(want.to_string())
    }
}

// tfsJson 的 upsert 行：带 _id 是「修改既有状态」，不带才是新建。
// pos 原样带回，避免只改 kind 时把状态顺序弄乱；mock 没有 pos 就省略。
fn stage_kind_upsert(stage: &StageInfo, kind: &str) -> serde_json::Value {
    let mut row = json!({"_id": stage.id, "name": stage.name, "kind": kind});
    if let Ok(pos) = stage.pos.parse::<u64>() {
        row["pos"] = json!(pos);
    }
    json!({ "upsert": [row] })
}

// 秒 -> 人话。秒级阈值下别显示成「1 分钟」，容易让人以为算错了。
pub fn human_age(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 86400 {
        format!("{} 天", s / 86400)
    } else if s >= 3600 {
        format!("{} 小时", s / 3600)
    } else if s >= 60 {
        format!("{} 分钟", s / 60)
    } else {
        format!("{} 秒", s.max(1))
    }
}

// ---- 会话标识 ----
//
// 多会话并行时必须能区分「谁在干哪条」，否则两件事会坏：
//   1. sweep 的「会话还活着就豁免」会互相顶——A 会话活着，B 会话的僵尸任务
//      就永远回收不掉（因为共用一个 agent 名，心跳文件是同一份）。
//   2. 任何 tb 命令顺带批量续命时，会把别人的任务也续上。
//
// 本地数据目录名。绑定（project）和会话标识（session）都放这里。
// 旧版叫 .tba，读到就顺手改名成 .tba——只改目录名，不动内容。
pub const LOCAL_DIR: &str = ".tba";
const LEGACY_DIR: &str = ".tbhub";

// 取 <dir> 下可用的本地数据目录。
// 有 .tba 直接用；只有 .tba 就先改名；改名失败（权限/占用）退回旧的，至少能用。
fn local_dir_at(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let cur = dir.join(LOCAL_DIR);
    if cur.is_dir() {
        return Some(cur);
    }
    let old = dir.join(LEGACY_DIR);
    if old.is_dir() {
        if std::fs::rename(&old, &cur).is_ok() {
            return Some(cur);
        }
        return Some(old);
    }
    None
}

// 解析顺序：TBA_AGENT 环境变量 > 向上找 .tba/session 文件 > "cli"。
// 用文件而不是环境变量作主通道，是因为 agent 每次跑命令都是新 shell，
// 环境变量不跨调用保留，而文件在。
pub fn current_agent() -> String {
    if let Ok(v) = std::env::var("TBA_AGENT") {
        let v = v.trim();
        if !v.is_empty() {
            return v.to_string();
        }
    }
    let mut dir = std::env::current_dir().ok();
    while let Some(d) = dir {
        if let Some(local) = local_dir_at(&d) {
            let p = local.join("session");
            if let Ok(s) = std::fs::read_to_string(&p) {
                if let Some(t) = s
                    .lines()
                    .map(|l| l.trim())
                    .find(|l| !l.is_empty() && !l.starts_with('#'))
                {
                    return t.to_string();
                }
            }
        }
        dir = d.parent().map(|p| p.to_path_buf());
    }
    "cli".to_string()
}

// 生成并记住当前目录的会话标识（tb hello）。
// 同一目录要跑多个会话，就用 --name 分别指定。
pub fn set_session(name: Option<&str>) -> Result<(String, std::path::PathBuf), String> {
    let tag = match name.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(t) => t.to_string(),
        None => {
            // 没有 rand 依赖，用纳秒时间戳 + pid 凑一个够用的短标识。
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0);
            format!("s-{:06x}", (nanos ^ ((std::process::id() as u64) << 13)) & 0xff_ffff)
        }
    };
    let dir = std::env::current_dir().map_err(|e| format!("拿不到当前目录: {e}"))?;
    let d = dir.join(LOCAL_DIR);
    std::fs::create_dir_all(&d).map_err(|e| format!("创建 {LOCAL_DIR} 目录失败: {e}"))?;
    let path = d.join("session");
    std::fs::write(&path, format!("{tag}\n")).map_err(|e| format!("写会话标识失败: {e}"))?;
    Ok((tag, path))
}

// 本地项目绑定：<目录>/.tba/project 存 project id。
//
// 和 .tba/session 用同一套「向上找」规则：在仓库子目录跑命令也能认出
// 父目录绑定的项目，不用每层都写一份。
pub fn read_project_binding() -> Option<String> {
    let mut dir = std::env::current_dir().ok();
    while let Some(d) = dir {
        if let Some(local) = local_dir_at(&d) {
            let p = local.join("project");
            if let Ok(s) = std::fs::read_to_string(&p) {
                if let Some(t) = s
                    .lines()
                    .map(|l| l.trim())
                    .find(|l| !l.is_empty() && !l.starts_with('#'))
                {
                    return Some(t.to_string());
                }
            }
        }
        dir = d.parent().map(|p| p.to_path_buf());
    }
    None
}

// 把 project id 记到指定目录的 .tba/project。返回写入的文件路径。
// 窗口「接入项目」可以选任意目录，不能写死进程 cwd。
pub fn write_project_binding_at(
    dir: &std::path::Path,
    project_id: &str,
) -> Result<std::path::PathBuf, String> {
    let d = dir.join(LOCAL_DIR);
    std::fs::create_dir_all(&d).map_err(|e| format!("创建 {LOCAL_DIR} 目录失败: {e}"))?;
    let path = d.join("project");
    std::fs::write(&path, format!("{project_id}\n"))
        .map_err(|e| format!("写项目绑定失败: {e}"))?;
    Ok(path)
}

pub fn write_project_binding(project_id: &str) -> Result<std::path::PathBuf, String> {
    let dir = std::env::current_dir().map_err(|e| format!("拿不到当前目录: {e}"))?;
    write_project_binding_at(&dir, project_id)
}

// 当前目录名，给「没指定项目名」时兜底用。
pub fn cwd_name() -> String {
    std::env::current_dir()
        .ok()
        .and_then(|d| {
            d.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "tb-project".to_string())
}

pub struct Ctx {
    pub tb: Tb,
    pub map: ToolMap,
}

impl Ctx {
    pub fn new(store: Store, refresh: bool) -> Result<Ctx, String> {
        let tb = crate::tb::shared(&store, refresh)?;
        let overrides = tb.cfg.tool_overrides.clone();
        let map = ToolMap::resolve(&tb.tools, &overrides);
        Ok(Ctx { tb, map })
    }

    fn need(&self, role: &str, name: &Option<String>) -> Result<String, String> {
        name.clone().ok_or_else(|| {
            // 过期覆盖值是这类报错最常见的原因：config 里写着旧工具名，看着「配了」其实没生效。
            let stale = self
                .map
                .stale_overrides
                .iter()
                .find(|(r, _)| r == role)
                .map(|(_, t)| {
                    format!("\n注意：config.toml 里 {role} = \"{t}\" 在当前工具集里不存在，已忽略。")
                })
                .unwrap_or_default();
            format!(
                "MCP 工具列表里找不到「{role}」角色的工具。{stale}\n\
                 跑 `tba tools` 看真实工具名和角色识别结果，或 `tba tools --overrides` \
                 直接生成一份可用的 [tool_overrides] 贴进 data/config.toml。"
            )
        })
    }

    pub fn list_projects(&mut self) -> Result<Vec<ProjectInfo>, String> {
        let tool = self.need("list_projects", &self.map.list_projects)?;
        // teambition.project.query 要求 projectId / tql / my 至少给一个。
        // 文档推荐用 TQL 的 involveMembers = me() 查"我参与的项目"，
        // 但 my=true 也被服务端明确接受，放第一位最省事。
        let candidates: [serde_json::Value; 5] = [
            json!({"my": true}),
            json!({"tql": "involveMembers = me() AND isTemplate = false"}),
            json!({"my": true, "pageSize": 100}),
            json!({"tql": "isTemplate = false"}),
            json!({}),
        ];
        let mut last_err = String::new();
        for base in candidates {
            match self.list_projects_page(&tool, base) {
                Ok(list) => {
                    let mut out = list;
                    out.sort_by(|a, b| a.name.cmp(&b.name));
                    out.dedup_by(|a, b| a.id == b.id);
                    return Ok(out);
                }
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    // 带分页地拉项目。服务端返回 nextPageToken 就继续翻。
    fn list_projects_page(
        &mut self,
        tool: &str,
        base: serde_json::Value,
    ) -> Result<Vec<ProjectInfo>, String> {
        let mut out: Vec<ProjectInfo> = Vec::new();
        let mut page_token: Option<String> = None;
        for _ in 0..20 {
            let mut args = base.clone();
            if let Some(t) = &page_token {
                if let Some(obj) = args.as_object_mut() {
                    // 请求参数名是 pageToken；nextPageToken 只是响应字段名。
                    obj.insert("pageToken".to_string(), json!(t));
                }
            }
            let res = self.tb.call(tool, args)?;
            let next = get_str(&res, &["nextPageToken", "next_page_token", "pageToken"]);
            let items: Vec<ProjectInfo> = extract_list(&res, 3)
                .iter()
                .filter_map(parse_project)
                .collect();
            out.extend(items);
            match next {
                Some(t) if !t.is_empty() => page_token = Some(t),
                _ => break,
            }
        }
        Ok(out)
    }

    // 建一个空白项目。
    //
    // project.create 只接受 name；传 organizationId 会被拒（not allowed）。
    // 返回体形状不稳定，所以优先从返回体取 id，取不到就重新列一遍按名字找。
    pub fn create_project(&mut self, name: &str) -> Result<ProjectInfo, String> {
        let tool = self.need("create_project", &self.map.create_project)?;
        let res = self.tb.call(&tool, json!({"name": name}))?;
        let inner = res.get("result").cloned().unwrap_or(serde_json::Value::Null);
        let id = get_str(&res, &["id", "_id", "projectId"])
            .or_else(|| get_str(&inner, &["id", "_id", "projectId"]));
        if let Some(id) = id {
            let pname = get_str(&res, &["name", "title"])
                .or_else(|| get_str(&inner, &["name", "title"]))
                .unwrap_or_else(|| name.to_string());
            return Ok(ProjectInfo { id, name: pname });
        }
        let list = self.list_projects()?;
        list.into_iter()
            .find(|p| p.name == name)
            .ok_or_else(|| format!("建项目「{name}」后查不到，请去网页确认。原始返回: {res}"))
    }

    // 确保项目存在（幂等）。解析顺序：显式 id > 显式名字 > 本地 .tba/project 绑定。
    // 返回 (项目, 是否新建)。allow_create=false 时找不到就报错，绝不静默新建。
    pub fn ensure_project(
        &mut self,
        name: Option<&str>,
        project_id: Option<&str>,
        allow_create: bool,
    ) -> Result<(ProjectInfo, bool), String> {
        let list = self.list_projects()?;
        if let Some(pid) = project_id.map(str::trim).filter(|s| !s.is_empty()) {
            // 显式 id 是用户给的：列表里查不到也照用（列表接口可能漏项），
            // 后续 ensure_stages / list_skills 会真正校验它。
            return match list.iter().find(|p| p.id == pid) {
                Some(p) => Ok(((*p).clone(), false)),
                None => {
                    eprintln!("提示: 项目列表里没找到 id「{pid}」，按给定 id 继续");
                    Ok((
                        ProjectInfo {
                            id: pid.to_string(),
                            name: pid.to_string(),
                        },
                        false,
                    ))
                }
            };
        }
        if let Some(name) = name.map(str::trim).filter(|s| !s.is_empty()) {
            let hits: Vec<&ProjectInfo> = list.iter().filter(|p| p.name == name).collect();
            return match hits.len() {
                1 => Ok(((*hits[0]).clone(), false)),
                0 if allow_create => Ok((self.create_project(name)?, true)),
                0 => Err(format!("没有名为「{name}」的项目。去掉 --project 并加 --name 来新建")),
                n => Err(format!(
                    "有 {n} 个项目都叫「{name}」。用 --project <id> 指定具体哪个"
                )),
            };
        }
        if let Some(bound) = read_project_binding() {
            return match list.iter().find(|p| p.id == bound) {
                Some(p) => Ok(((*p).clone(), false)),
                None => Err(format!(
                    "本地绑定指向的项目「{bound}」已不存在（可能被删了）。用 --name 或 --project 重新指定"
                )),
            };
        }
        Err("没指定项目。用 --project <id> 指定已有项目，或 --name <名字> 新建".to_string())
    }

    // 找项目的任务流 id。
    fn taskflow_id(&mut self, project_id: &str) -> Result<String, String> {
        if let Some(t) = &self.map.get_project {
            let res = self
                .tb
                .call_smart(t, &[("projectId", json!(project_id))])?;
            if let Some(id) = get_str(
                &res,
                &["taskflowId", "taskflow_id", "taskflow", "flowId", "flow_id"],
            ) {
                return Ok(id);
            }
            // 有时包了一层
            let inner = extract_list(&res, 2).into_iter().next();
            if let Some(inner) = inner {
                if let Some(id) = get_str(
                    &inner,
                    &["taskflowId", "taskflow_id", "taskflow", "flowId", "flow_id"],
                ) {
                    return Ok(id);
                }
            }
        }
        if let Some(t) = &self.map.list_taskflows {
            let res = self
                .tb
                .call_smart(t, &[("projectId", json!(project_id))])?;
            if let Some(first) = extract_list(&res, 3).into_iter().next() {
                if let Some(id) = get_str(&first, &["id", "_id", "taskflowId"]) {
                    return Ok(id);
                }
            }
        }
        Err("找不到项目的任务流。项目可能还没有任务流。".to_string())
    }

    pub fn list_stages(&mut self, project_id: &str) -> Result<Vec<StageInfo>, String> {
        let tf = self.taskflow_id(project_id)?;
        let mut out: Vec<StageInfo> = Vec::new();
        if let Some(t) = &self.map.list_stages {
            let res = self.tb.call_smart(
                t,
                &[
                    ("projectId", json!(project_id)),
                    ("taskflowId", json!(tf)),
                ],
            )?;
            out = extract_list(&res, 3)
                .iter()
                .filter_map(parse_stage)
                .collect();
        }
        if out.is_empty() {
            if let Some(t) = &self.map.get_taskflow {
                let res = self
                    .tb
                    .call_smart(t, &[("taskflowId", json!(tf)), ("projectId", json!(project_id))])?;
                out = extract_list(&res, 3)
                    .iter()
                    .filter_map(parse_stage)
                    .collect();
            }
        }
        out.sort_by_key(|s| s.name.clone());
        out.dedup_by(|a, b| a.id == b.id);
        Ok(out)
    }

    // 建一个工作流状态（= TBHub 的阶段）。
    //
    // 真实 Teambition 用 project.taskflow-update 的 tfsJson upsert：
    //   {"upsert":[{"name":"X","kind":"end"}]}
    // 该工具 schema 是 additionalProperties:false，只能传
    // projectId / taskflowId / tfsJson，**传 name 会被整体拒掉**
    // （name 在那个工具里是「重命名工作流」，语义完全不对）。
    // mock 用 taskflowstatus.create，直接收 name/title。
    // 两套参数形状不兼容，按工具名分派，别混发。
    //
    // remove_id 非空时先 remove 旧状态再 upsert 同名：服务端 upsert 同名会报
    // "X exists"，改 kind（或改名）只能 remove + upsert 放同一次调用（实测）。
    fn create_stage(
        &mut self,
        project_id: &str,
        tf: &str,
        name: &str,
        kind: &str,
        remove_id: Option<&str>,
    ) -> Result<(), String> {
        let tools = self.tool_candidates(
            &self.map.create_stage,
            &[
                "teambition.project.taskflow-update",
                "teambition.taskflowstatus.create",
            ],
        );
        let mut tfs = json!({"upsert": [{"name": name, "kind": kind}]});
        if let Some(id) = remove_id {
            tfs["remove"] = json!([id]);
        }
        let tfs = tfs.to_string();
        let mut last_err = String::new();
        for t in &tools {
            let args = if t.contains("taskflow-update") {
                json!({"projectId": project_id, "taskflowId": tf, "tfsJson": tfs})
            } else {
                json!({"projectId": project_id, "taskflowId": tf,
                       "name": name, "title": name, "kind": kind})
            };
            match self.tb.call(t, args) {
                Ok(_) => return Ok(()),
                Err(e) => last_err = e,
            }
        }
        Err(if last_err.is_empty() {
            "找不到可用的建阶段工具".to_string()
        } else {
            last_err
        })
    }

    // 就地改已有阶段的 kind：tfsJson.upsert 带 _id，保留 tfsId，不 remove。
    // 只有 taskflow-update 这个工具认识 tfsJson；mock 的 create 工具收不到这种参数，
    // 别乱发（发了也可能被当成新建同名状态）。
    fn set_stage_kind(
        &mut self,
        project_id: &str,
        tf: &str,
        stage: &StageInfo,
        kind: &str,
    ) -> Result<(), String> {
        let tools = self.tool_candidates(
            &self.map.create_stage,
            &["teambition.project.taskflow-update"],
        );
        let tfs = stage_kind_upsert(stage, kind).to_string();
        let mut last_err = String::new();
        for t in &tools {
            if !t.contains("taskflow-update") {
                continue;
            }
            let args = json!({"projectId": project_id, "taskflowId": tf, "tfsJson": tfs});
            match self.tb.call(t, args) {
                Ok(_) => return Ok(()),
                Err(e) => last_err = e,
            }
        }
        Err(if last_err.is_empty() {
            "找不到可用的 taskflow-update 工具，无法就地改 kind".to_string()
        } else {
            last_err
        })
    }

    // 补齐 5 个阶段（工作流状态 / tfs）。缺哪个建哪个；已有但 kind 落后的就地校正。
    // 返回最终阶段列表。
    // skill / mem 两个用途状态不在 ALL_STAGES 里，由 ensure_state 单独补。
    //
    // kind 三态（实测 + 官方文档）：start(开始) / unset(进行中) / end(结束)。
    // 按阶段名固定分配：未完成=start、进行中/待回复/已解决=unset、已完成=end。
    // 已解决是 unset（进行态），这样已解决任务仍可挂子任务；只有已完成才是 end。
    // 约束：start 整个任务流只能有一个（建第二个报 ShouldOnlyOneStartStatus），
    // 所以若 start 已被别的状态占用，未完成退化为 unset。
    pub fn ensure_stages(&mut self, project_id: &str) -> Result<Vec<StageInfo>, String> {
        let tf = self.taskflow_id(project_id)?;
        let mut stages = self.list_stages(project_id)?;
        let mut created: Vec<String> = Vec::new();
        let mut adjusted: Vec<String> = Vec::new();
        for want in ALL_STAGES {
            let has_start = stages.iter().any(|s| s.kind == "start");
            let existing = stages.iter().find(|s| s.name == want).cloned();
            match existing {
                None => {
                    let kind = stage_kind(want, has_start);
                    self.create_stage(project_id, &tf, want, kind, None)?;
                    created.push(want.to_string());
                }
                Some(s) => {
                    let Some(new_kind) = stage_kind_change(want, &s.kind, has_start) else {
                        continue;
                    };
                    self.set_stage_kind(project_id, &tf, &s, &new_kind)?;
                    adjusted.push(format!("{}({}→{})", want, s.kind, new_kind));
                }
            }
        }
        // 新建 / 改动后都重新拉一次：既保证 id 准确，也回读确认 kind 真的落库。
        if !created.is_empty() || !adjusted.is_empty() {
            let fresh = self.list_stages(project_id)?;
            if fresh.is_empty() {
                return Err("阶段改动后回读为空，请去 Teambition 网页确认".to_string());
            }
            for want in ALL_STAGES {
                if let Some(s) = fresh.iter().find(|s| s.name == want) {
                    let has_start = fresh.iter().any(|s| s.kind == "start");
                    let expected = stage_kind(want, has_start);
                    if s.kind != expected && s.kind != "start" {
                        return Err(format!(
                            "阶段「{want}」回读 kind={}，期望 {}（id={}）",
                            s.kind, expected, s.id
                        ));
                    }
                }
            }
            stages = fresh;
        }
        if !created.is_empty() {
            eprintln!("已创建阶段: {}", created.join("、"));
        }
        if !adjusted.is_empty() {
            eprintln!("已校正阶段 kind: {}", adjusted.join("、"));
        }
        Ok(stages)
    }

    pub fn find_stage<'a>(&self, stages: &'a [StageInfo], name: &str) -> Option<&'a StageInfo> {
        stages.iter().find(|s| s.name == name)
    }

    // 解析项目绑定的某个「任务类型」id（sfc）。skill / 项目记忆 共用。
    //
    // 任务类型不是阶段，而是第 4 维（sfc）。每个项目按名字解析同名类型：
    //   1) 先 sfc-query 按 projectId 拉全部类型，**精确等值**匹配 name；
    //   2) 查不到就用 sfc-create 建一个（带 projectId + taskflowId，项目绑定）。
    // 注意必须精确等值匹配：曾经误建过「项目skill」类型，包含 "skill"
    // 但不是同一个，不能用 contains 匹配。
    #[allow(dead_code)] // 保留：任务类型/标签是 Teambition 的原生维度，当前流程不用但封装还有价值
    pub fn resolve_task_type_id(
        &mut self,
        project_id: &str,
        name: &str,
    ) -> Result<String, String> {
        // 1) 先查。只传 projectId：sfc-query 按项目过滤即可，
        //    且不能传 taskflowId——build_args 的模糊匹配会把它错配到 id 属性上。
        if let Some(t) = &self.map.list_task_types {
            if let Ok(res) = self.tb.call_smart(t, &[("projectId", json!(project_id))]) {
                for item in extract_list(&res, 3) {
                    let n = get_str(&item, &["name", "title", "sfcName"]).unwrap_or_default();
                    if n == name {
                        if let Some(id) = get_str(&item, &["id", "_id", "sfcId"]) {
                            return Ok(id);
                        }
                    }
                }
            }
        }
        // 2) 建（只有这一步才需要 taskflowId）
        let tf = self.taskflow_id(project_id)?;
        let t = self
            .map
            .create_task_type
            .clone()
            .ok_or(format!(
                "MCP 工具集里找不到「任务类型」(sfc) 查询/创建工具，无法初始化 {name} 类型"
            ))?;
        let res = self.tb.call(
            &t,
            json!({"projectId": project_id, "taskflowId": tf, "name": name}),
        )?;
        // 返回体是 {"code":200,"result":{"id":"...","name":"..."}}——
        // id 埋在 result 里，直接取顶层会取不到（skill 因为先查后建，一直没暴露这个坑）。
        get_str(&res, &["id", "_id", "sfcId"])
            .or_else(|| {
                res.get("result")
                    .and_then(|r| get_str(r, &["id", "_id", "sfcId"]))
            })
            .ok_or_else(|| format!("创建 {name} 任务类型失败，无法解析 id: {res}"))
    }

    // 查一个「工作流状态」（tfs）。找不到返回 None。
    //
    // skill / mem 都是这类状态：不是阶段、不参与生命周期，只是用途标记。
    // 所以不能走 ensure_stages（那会按 5 个阶段名去建），要单独按名字查/建。
    pub fn find_state(&mut self, project_id: &str, name: &str) -> Result<Option<StageInfo>, String> {
        Ok(self
            .list_stages(project_id)?
            .into_iter()
            .find(|s| s.name == name))
    }

    // 查一个工作流状态，没有就建。kind 用 stage_kind 按名字定：
    // 普通用途状态（如旧调用）默认 unset；skill/mem 是结束态(end)。
    // 幂等：已存在且 kind 正确直接返回；已存在但 kind 落后（老项目 skill/mem 是 unset）
    // 则 remove 旧 id + upsert 同名 end（服务端 upsert 同名会报 exists，只能同一次调用里
    // remove + upsert），实现就地迁移。新 id 会变，任务靠状态名引用，不受影响。
    pub fn ensure_state(&mut self, project_id: &str, name: &str) -> Result<StageInfo, String> {
        let want = stage_kind(name, false);
        let remove_id = match self.find_state(project_id, name)? {
            Some(s) if s.kind == want => return Ok(s),
            Some(s) => Some(s.id), // kind 落后：remove + upsert 换掉（upsert 同名报 exists）
            None => None,
        };
        let tf = self.taskflow_id(project_id)?;
        self.create_stage(project_id, &tf, name, want, remove_id.as_deref())?;
        self.find_state(project_id, name)?
            .ok_or_else(|| format!("建了状态「{name}」但查不到，请去 Teambition 网页确认"))
    }

    // 建一条「普通 Task + 指定状态」的任务，正文写进备注。
    //
    // Teambition 只允许把任务**建在 start 状态**（否则报
    // "taskflowstatus should be start kind"），所以统一走「先建在未完成 → 再挪到目标状态」。
    // 标题 = content，正文 = note。
    pub fn create_marked_task(
        &mut self,
        project_id: &str,
        title: &str,
        note: &str,
        state: &StageInfo,
    ) -> Result<String, String> {
        let stages = self.ensure_stages(project_id)?;
        let start = self
            .find_stage(&stages, STAGE_TODO)
            .ok_or_else(|| format!("缺少「{STAGE_TODO}」阶段（建任务必须先落在 start 状态）"))?
            .clone();
        let id = self.create_task(project_id, &start, title, note, "")?;
        self.move_task_if_changed(&id, "", state)?;
        Ok(id)
    }

    pub fn list_tasks(
        &mut self,
        project_id: &str,
        stage: &StageInfo,
    ) -> Result<Vec<TaskInfo>, String> {
        let tool = self.need("list_tasks", &self.map.list_tasks)?;
        // Teambition 查任务走 TQL。**阶段 id 是工作流状态 id（tfs）**，
        // TQL 字段名是 taskflowstatusId（tfsId 也行）。
        // 用 stageId 查会返回 0 条但**仍然报成功**——stageId 在任务对象里
        // 是「任务列表」id，跟阶段不是一回事。这是最阴的坑，所以
        // taskflowstatusId 必须放第一位，stageId 只能垫底。
        let sid = stage.id.replace('\'', "");
        // 前两条是精确筛选：成功就认，空也认（这个阶段真的没任务）。
        // enrichFields=tag：让返回带 tagNames，claim 才能按「项目记忆」标签跳过记忆分片。
        let precise: [serde_json::Value; 2] = [
            json!({"projectId": project_id, "enrichFields": "tag",
                   "tql": format!("taskflowstatusId = '{sid}' AND isArchived = false")}),
            json!({"projectId": project_id, "enrichFields": "tag",
                   "tql": format!("tfsId = '{sid}' AND isArchived = false")}),
        ];
        // 后三条是粗筛：只有筛出东西才算数，空就继续换。
        let loose: [serde_json::Value; 3] = [
            json!({"projectId": project_id, "enrichFields": "tag",
                   "tql": format!("stageId = '{sid}' AND isArchived = false")}),
            json!({"projectId": project_id, "enrichFields": "tag", "tql": format!("isArchived = false")}),
            json!({"projectId": project_id, "enrichFields": "tag"}),
        ];
        let mut last_err = String::new();
        for (i, base) in precise.into_iter().chain(loose).enumerate() {
            match self.list_tasks_page(&tool, base) {
                Ok(list) => {
                    // 粗筛可能把别的阶段也带回来，按阶段 id 收敛。
                    // stage_id 为空说明服务端没回阶段信息，保留。
                    let mut out: Vec<TaskInfo> = list
                        .into_iter()
                        .filter(|t| t.stage_id.is_empty() || t.stage_id == stage.id)
                        .collect();
                    // 按创建时间最早。创建时间为空的排最后。
                    out.sort_by(|a, b| {
                        let ea = a.created.is_empty();
                        let eb = b.created.is_empty();
                        match (ea, eb) {
                            (true, true) => std::cmp::Ordering::Equal,
                            (true, false) => std::cmp::Ordering::Greater,
                            (false, true) => std::cmp::Ordering::Less,
                            (false, false) => a.created.cmp(&b.created),
                        }
                    });
                    // 精确筛选（前两条）成功即返回，空也返回；
                    // 粗筛空结果不可信，继续换下一种查法。
                    if i < 2 || !out.is_empty() {
                        return Ok(out);
                    }
                }
                Err(e) => last_err = e,
            }
        }
        if last_err.is_empty() {
            Ok(Vec::new())
        } else {
            Err(last_err)
        }
    }

    // 按看板列查任务（不按工作流状态）。
    //
    // 用于「列1 里有什么」这种判断：用户可能把任意状态的任务拖回列1，
    // 按状态查会漏掉它们。
    //
    // 只能全量拉再本地筛：TQL 里 `stageId = '<列id>'` 实测返回 0 条却报成功
    // （跟按 tfsId 查不是一回事），没法靠它过滤。任务多的项目会慢一点，
    // 但正确性优先——按列查错会让「拖回列1 重接」整个失效。
    pub fn list_tasks_in_list(
        &mut self,
        project_id: &str,
        list_id: &str,
    ) -> Result<Vec<TaskInfo>, String> {
        let tool = self.need("list_tasks", &self.map.list_tasks)?;
        let base = json!({
            "projectId": project_id,
            "enrichFields": "tag",
            "tql": "isArchived = false"
        });
        let list = self.list_tasks_page(&tool, base)?;
        let mut out: Vec<TaskInfo> = list
            .into_iter()
            .filter(|t| t.list_id == list_id)
            .collect();
        out.sort_by(|a, b| {
            let ea = a.created.is_empty();
            let eb = b.created.is_empty();
            match (ea, eb) {
                (true, true) => std::cmp::Ordering::Equal,
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                (false, false) => a.created.cmp(&b.created),
            }
        });
        Ok(out)
    }

    // 带分页地拉任务。nextPageToken 为空才算翻完。
    fn list_tasks_page(
        &mut self,
        tool: &str,
        base: serde_json::Value,
    ) -> Result<Vec<TaskInfo>, String> {
        let mut out: Vec<TaskInfo> = Vec::new();
        let mut page_token: Option<String> = None;
        for _ in 0..50 {
            let mut args = base.clone();
            if let Some(t) = &page_token {
                if let Some(obj) = args.as_object_mut() {
                    // 请求参数名是 pageToken；nextPageToken 只是响应字段名。
                    obj.insert("pageToken".to_string(), json!(t));
                }
            }
            let res = self.tb.call(tool, args)?;
            let next = get_str(&res, &["nextPageToken", "next_page_token", "pageToken"]);
            let items: Vec<TaskInfo> = extract_list(&res, 3)
                .iter()
                .filter_map(parse_task)
                .collect();
            out.extend(items);
            match next {
                Some(t) if !t.is_empty() => page_token = Some(t),
                _ => break,
            }
        }
        Ok(out)
    }

    // 拉项目下的全部任务（不按阶段过滤）。用于按任务类型(sfc)筛 skill。
    #[allow(dead_code)] // 保留：任务类型/标签是 Teambition 的原生维度，当前流程不用但封装还有价值
    pub fn list_all_tasks(&mut self, project_id: &str) -> Result<Vec<TaskInfo>, String> {
        let tool = self.need("list_tasks", &self.map.list_tasks)?;
        // enrichFields=tag：让返回带 tagNames，记忆分片靠「项目记忆」标签识别。
        let candidates: [serde_json::Value; 2] = [
            json!({"projectId": project_id, "tql": "isArchived = false", "enrichFields": "tag"}),
            json!({"projectId": project_id, "enrichFields": "tag"}),
        ];
        let mut last_err = String::new();
        for base in candidates {
            match self.list_tasks_page(&tool, base) {
                Ok(list) => return Ok(list),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    pub fn create_task(
        &mut self,
        project_id: &str,
        stage: &StageInfo,
        title: &str,
        content: &str,
        sfc_id: &str,
    ) -> Result<String, String> {
        self.create_task_with_parent(project_id, stage, title, content, sfc_id, "")
    }

    /// 同 create_task，额外把 parentTaskId 传给 task.create（服务端已确认支持子任务）。
    pub fn create_task_with_parent(
        &mut self,
        project_id: &str,
        stage: &StageInfo,
        title: &str,
        content: &str,
        sfc_id: &str,
        parent_task_id: &str,
    ) -> Result<String, String> {
        let tool = self.need("create_task", &self.map.create_task)?;
        // Teambition：content 是标题，note 是正文。
        // task.create 的 schema 是 additionalProperties:false，
        // **传 stageId 会被整体拒掉**（stageId 是任务列表 id，不是阶段 id），
        // 只能用 taskflowstatusId / tfsName 指定工作流状态。
        // sfcId 是「任务类型」维度（第 4 维），skill 任务就靠它标记；
        // 普通任务不传（用默认 Task 类型）。
        let mut direct: Vec<serde_json::Value> = Vec::new();
        if sfc_id.is_empty() {
            direct.push(json!({"projectId": project_id, "taskflowstatusId": stage.id,
                   "content": title, "note": content}));
            direct.push(json!({"projectId": project_id, "tfsName": stage.name,
                   "content": title, "note": content}));
        } else {
            direct.push(json!({"projectId": project_id, "taskflowstatusId": stage.id,
                   "sfcId": sfc_id, "content": title, "note": content}));
            direct.push(json!({"projectId": project_id, "tfsName": stage.name,
                   "sfcId": sfc_id, "content": title, "note": content}));
        }
        if !parent_task_id.is_empty() {
            for args in &mut direct { args["parentTaskId"] = json!(parent_task_id); }
        }
        let mut last_err = String::new();
        for args in &direct {
            match self.tb.call(&tool, args.clone()) {
                Ok(res) => {
                    if let Some(id) = get_str(&res, &["id", "_id", "taskId", "task_id"]) {
                        return Ok(id);
                    }
                    last_err = format!("任务已创建但无法解析 id: {}", res);
                }
                Err(e) => last_err = e,
            }
        }
        // 真实 Teambition 规定：任务只能建在 kind=start 的工作流状态里，
        // 建到别的状态会报 "taskflowstatus should be start kind"。
        // 而 4 个阶段里只有一个能是 start（服务端限制），其余阶段就要走
        // 「先建（落默认 start 态）→ 再挪到目标阶段」两步。
        let mut fallback = json!({"projectId": project_id, "content": title, "note": content});
        if !sfc_id.is_empty() {
            fallback["sfcId"] = json!(sfc_id);
        }
        if !parent_task_id.is_empty() {
            fallback["parentTaskId"] = json!(parent_task_id);
        }
        let res = self
            .tb
            .call(&tool, fallback)
            .map_err(|e| {
                format!(
                    "直接建到「{}」失败（{}）；退化为「先建再挪」也失败：{}",
                    stage.name, last_err, e
                )
            })?;
        let id = get_str(&res, &["id", "_id", "taskId", "task_id"])
            .ok_or_else(|| format!("任务已创建但无法解析 id: {}", res))?;
        self.move_task(&id, stage)?;
        Ok(id)
    }

    // 给任务打标签（按名称，服务端关联到已有标签；项目里没有会自动建）。
    // 记忆分片靠「项目记忆」标签被识别，所以建完分片必须打上。
    #[allow(dead_code)] // 保留：任务类型/标签是 Teambition 的原生维度，当前流程不用但封装还有价值
    pub fn add_task_tag(&mut self, task_id: &str, tag: &str) -> Result<(), String> {
        let tool = self
            .find_tool("teambition.task.update-tags")
            .ok_or("MCP 工具集里找不到打标签工具（task.update-tags）")?;
        self.tb.call(&tool, json!({"taskId": task_id, "add": tag}))?;
        Ok(())
    }

    pub fn update_task_content(
        &mut self,
        task_id: &str,
        title: &str,
        content: &str,
    ) -> Result<(), String> {
        let tool = self.need("update_task", &self.map.update_task)?;
        // **标题和备注分两次调用，绝不混在一个请求里**。
        //
        // 实测（2026-10-27，三轮验证）：只传 `{"note": ...}` → 备注更新成功、标题不变；
        // 只传 `{"content": ...}` → 标题更新。混传的结果历史上出现过「标题被写成备注」，
        // 所以这里分开调，各管一个字段，行为确定。
        //
        // 备注(note) 是内置字段：不占自定义字段额度、网页任务详情直接可见可编辑，
        // 项目记忆和 skill 的正文都存在这里。
        if !title.trim().is_empty() {
            self.tb
                .call(&tool, json!({"taskId": task_id, "content": title}))?;
        }
        if !content.trim().is_empty() {
            self.tb
                .call(&tool, json!({"taskId": task_id, "note": content}))?;
        }
        Ok(())
    }

    /// 把已有任务改挂到目标父任务（Teambition task.update-parent）。
    /// 同 tag 复用旧任务时用它把父从旧 lead 迁到当前 lead，避免父子关系留在旧会话。
    pub fn update_task_parent(&mut self, task_id: &str, parent_task_id: &str) -> Result<(), String> {
        if task_id.trim().is_empty() || parent_task_id.trim().is_empty() {
            return Ok(());
        }
        let tool = self
            .find_tool("teambition.task.update-parent")
            .or_else(|| self.find_tool_suffix("task.update-parent"))
            .or_else(|| self.find_tool_suffix("task_update_parent"))
            .ok_or("MCP 工具集里找不到改父任务工具（task.update-parent）")?;
        self.tb
            .call(&tool, json!({"taskId": task_id, "targetId": parent_task_id}))?;
        Ok(())
    }

    // 覆盖式写入任务备注（note）：每次直接替换整段内容，返回写入的文字。
    // 简报和交付报告共用同一条 note，后写覆盖前写——读回的永远是最新一段，
    // 不会把派活简报和报告拼在一起重复计费。
    //
    // 为什么 agent 写备注而不是评论：
    //   1. 一个 agent 一个任务，不存在多个 agent 同时写同一条备注的覆盖问题。
    //   2. 评论留给用户。agent 不写评论，wait 读评论时就只会读到用户的话，
    //      不用再靠「内容是不是纯数字」去猜这条是谁发的。
    //   3. 备注在网页任务详情第一屏可见，结论不会被评论淹没。
    pub fn write_task_note(&mut self, task_id: &str, md: &str) -> Result<String, String> {
        let text = md.trim();
        if text.is_empty() {
            return Err("要写进备注的内容是空的".into());
        }
        self.update_task_content(task_id, "", text)?;
        Ok(text.to_string())
    }

    // 在已发现的工具列表里按名字找工具。服务端工具集会变，
    // 不能只认 ToolMap 里那一个映射。
    fn find_tool(&self, name: &str) -> Option<String> {
        self.tb
            .tools
            .iter()
            .find(|t| t.name == name)
            .map(|t| t.name.clone())
    }

    // 去重保序地收集候选工具名：映射优先，再按已知工具名补。
    fn tool_candidates(&self, mapped: &Option<String>, extra: &[&str]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if let Some(m) = mapped {
            if !m.is_empty() && !out.iter().any(|x| x == m) {
                out.push(m.clone());
            }
        }
        for e in extra {
            if let Some(n) = self.find_tool(e) {
                if !out.iter().any(|x| *x == n) {
                    out.push(n);
                }
            }
        }
        out
    }

    // 普通任务更新工具不接受状态字段（服务端报 arguments.taskflowstatusId is not allowed），
    // 不是状态流转工具。名字以 task.update / task_update 结尾的都是普通更新，
    // update-status / update_status 不会被这条规则排除。
    fn is_plain_task_update_tool(name: &str) -> bool {
        let n = name.to_ascii_lowercase();
        n.ends_with("task.update") || n.ends_with("task_update")
    }

    // task.move 是「把任务移到另一个项目」，需要 projectId，不是改工作流状态的工具。
    // 误用会报 arguments.projectId is required，绝不能拿它做状态流转兜底。
    fn is_task_move_tool(name: &str) -> bool {
        let n = name.to_ascii_lowercase();
        n.ends_with("task.move") || n.ends_with("task_move")
    }

    // 改工作流状态。已经是目标状态就跳过。
    // 真实服务端把任务设成「它当前的状态」会报 internal error
    // （contract_violation），不是幂等成功——所以必须自己挡掉 no-op。
    pub fn move_task_if_changed(
        &mut self,
        task_id: &str,
        current_stage_id: &str,
        to: &StageInfo,
    ) -> Result<(), String> {
        if !current_stage_id.is_empty() && current_stage_id == to.id {
            return Ok(());
        }
        self.move_task(task_id, to)
    }

    pub fn move_task(&mut self, task_id: &str, to: &StageInfo) -> Result<(), String> {
        // 真实 Teambition：task.update-status，按 taskflowstatusId 或 tfsName。
        // task.move 是「把任务移到另一个项目」，需要 projectId，绝不做状态流转兜底。
        let tools = self.tool_candidates(
            &self.map.move_task,
            &["teambition.task.update-status"],
        );
        // 不是状态流转工具：即使 tool_overrides / 候选里手滑配了 task.update / task.move，
        // 也在候选阶段挡掉，别让 arguments.taskflowstatusId is not allowed /
        // arguments.projectId is required 变成用户看到的最终错误。
        let tools: Vec<String> = tools
            .into_iter()
            .filter(|t| !Self::is_plain_task_update_tool(t) && !Self::is_task_move_tool(t))
            .collect();
        // 只用合法参数形状：taskId + taskflowstatusId 或 tfsName（二选一）。
        // 旧第三形状多传了 "id" 且同时带两个状态字段，服务端 additionalProperties=false
        // 会报 arguments.id is not allowed，绝不能再用。
        let arg_shapes: [serde_json::Value; 2] = [
            json!({"taskId": task_id, "taskflowstatusId": to.id}),
            json!({"taskId": task_id, "tfsName": to.name}),
        ];
        let mut last_err = String::new();
        for t in &tools {
            for args in &arg_shapes {
                match self.tb.call(t, args.clone()) {
                    Ok(_) => return Ok(()),
                    Err(e) => last_err = e,
                }
            }
        }
        Err(if last_err.is_empty() {
            "找不到可用的任务状态流转工具".to_string()
        } else {
            last_err
        })
    }

    // ---- 看板列（任务列表）----
    //
    // 四个维度别混：
    //   taskflowstatusId(tfs) = 工作流状态 = TBHub 的阶段（能建能改）
    //   stageId / taskListId  = 任务列表 = 看板列（新版 MCP 能查、能建、能改名）
    //   sfcId                 = 任务类型
    //   tasklistId / taskGroupId = 任务的容器分组，跟列不是一回事；建列必须挂在分组下

    fn find_tool_suffix(&self, suf: &str) -> Option<String> {
        self.tb
            .tools
            .iter()
            .map(|t| t.name.clone())
            .find(|n| n.to_lowercase().ends_with(suf))
    }

    // 拉项目的看板列（id + 列名）。
    // 新版 MCP 也有 task-list-create / update-name / order-update，见 ensure_tasklists。
    pub fn task_lists(&mut self, project_id: &str) -> Result<Vec<ListInfo>, String> {
        let tool = self
            .find_tool_suffix("task-list-query")
            .ok_or("MCP 工具集里找不到看板列查询工具（task-list-query）")?;
        let res = self
            .tb
            .call_smart(&tool, &[("projectId", json!(project_id))])?;
        let mut out: Vec<ListInfo> = Vec::new();
        for item in extract_list(&res, 3) {
            let id = get_str(&item, &["id", "_id", "taskListId", "stageId"]);
            let name = get_str(&item, &["name", "title"]);
            if let (Some(id), Some(name)) = (id, name) {
                if !out.iter().any(|l| l.id == id) {
                    out.push(ListInfo { id, name });
                }
            }
        }
        Ok(out)
    }

    /// 项目里第一个任务分组（API 字段 tasklistId）的 id。
    /// 新建看板列必须挂在某个分组下；真实项目自带「默认分组」，不擅自新建分组。
    fn default_task_group(&mut self, project_id: &str) -> Result<String, String> {
        let tool = self
            .find_tool_suffix("task-group-query")
            .ok_or("工具集里没有 task-group-query，取不到任务分组")?;
        let res = self
            .tb
            .call_smart(&tool, &[("projectId", json!(project_id))])?;
        for item in extract_list(&res, 3) {
            if let Some(id) = get_str(&item, &["id", "_id", "taskGroupId", "tasklistId"]) {
                return Ok(id);
            }
        }
        Err(format!(
            "项目 {project_id} 里没有任务分组；tba 不擅自新建分组，请到网页建一个"
        ))
    }

    /// 自动补齐 6 个中文看板列（含「记忆」），并把老项目的数字列 1~5 直接改名成中文名。
    ///
    /// 2026-11 实测：新版 MCP 有 `teambition.project.task-list-create`
    /// （projectId + taskGroupId + name，不传 prevTaskListId 即追加到末尾）和
    /// `task-list-update-name`（projectId + taskListId + name）。
    /// 旧版「列只能网页手动建」的结论已作废。
    ///
    /// 幂等：先查再改再补，只动缺的和老数字列，不删多余的列（比如用户自己的「归档」）。
    /// 任何一步失败都只记进 errors，不抛错、不阻断领任务 —— 让调用方打兜底引导。
    pub fn ensure_tasklists(&mut self, project_id: &str) -> TasklistResult {
        let mut out = TasklistResult::default();
        let lists = match self.task_lists(project_id) {
            Ok(v) => v,
            Err(e) => {
                out.errors.push(format!("查不到看板列: {e}"));
                return out;
            }
        };
        out.names = lists.iter().map(|l| l.name.clone()).collect();

        // 老数字列改名。目标中文列已经存在就跳过，免得改出两个同名列。
        let mut renames: Vec<(String, &str, &str)> = Vec::new();
        for (old, new) in TASKLIST_LEGACY {
            if out.names.iter().any(|n| n.as_str() == new) {
                continue;
            }
            if let Some(l) = lists.iter().find(|l| l.name == old) {
                renames.push((l.id.clone(), old, new));
            }
        }
        if !renames.is_empty() {
            match self.find_tool_suffix("task-list-update-name") {
                Some(tool) => {
                    for (id, old, new) in renames {
                        match self.tb.call_smart(
                            &tool,
                            &[
                                ("projectId", json!(project_id)),
                                ("taskListId", json!(id)),
                                ("name", json!(new)),
                            ],
                        ) {
                            Ok(_) => {
                                out.renamed.push(format!("{old}→{new}"));
                                if let Some(i) = out.names.iter().position(|n| n.as_str() == old) {
                                    out.names[i] = new.to_string();
                                }
                            }
                            Err(e) => {
                                out.errors.push(format!("列「{old}」改名「{new}」失败: {e}"))
                            }
                        }
                    }
                }
                None => out.errors.push(
                    "这个 MCP 工具集没有 task-list-update-name（老版本服务端），数字列改不了名"
                        .to_string(),
                ),
            }
        }

        let missing: Vec<&str> = TASKLIST_WANT
            .iter()
            .copied()
            .filter(|w| !out.names.iter().any(|n| n == w))
            .collect();
        if missing.is_empty() {
            return out;
        }

        let create_tool = match self.find_tool_suffix("task-list-create") {
            Some(t) => t,
            None => {
                out.errors.push(
                    "这个 MCP 工具集没有 task-list-create（老版本服务端），只能网页手动建列"
                        .to_string(),
                );
                return out;
            }
        };
        let group = match self.default_task_group(project_id) {
            Ok(id) => id,
            Err(e) => {
                out.errors.push(e);
                return out;
            }
        };
        // 按队列→关闭的语义顺序建：不传 prevTaskListId 时服务端追加到末尾。
        for name in missing {
            match self.tb.call_smart(
                &create_tool,
                &[
                    ("projectId", json!(project_id)),
                    ("taskGroupId", json!(&group)),
                    ("name", json!(name)),
                ],
            ) {
                Ok(_) => {
                    out.created.push(name.to_string());
                    out.names.push(name.to_string());
                }
                Err(e) => out.errors.push(format!("建列「{name}」失败: {e}")),
            }
        }
        // 回读一次，以服务端为准（顺序/名字可能被服务端改过）。
        if !out.created.is_empty() || !out.renamed.is_empty() {
            if let Ok(v) = self.task_lists(project_id) {
                out.names = v.into_iter().map(|l| l.name).collect();
            }
        }
        out
    }

    // 把任务挪到指定列名的看板列。
    //
    // 返回 Ok(true)=已在目标列或移成功，Ok(false)=没移（列名不存在 / 工具缺失 /
    // 接口拒），调用方只打警告，**绝不因为移列失败而中断流程**。
    //
    // 先查列清单再动：列名不存在就直接返回，别白打一次接口；
    // 已经在目标列也直接返回——真实服务端对「挪到它已经所在的列」不保证成功。
    pub fn move_to_list(
        &mut self,
        task_id: &str,
        project_id: &str,
        list_name: &str,
    ) -> Result<bool, String> {
        if list_name.trim().is_empty() {
            return Ok(false);
        }
        let Some(tool) = self.map.move_to_list.clone() else {
            return Ok(false);
        };
        let lists = self.task_lists(project_id).unwrap_or_default();
        let Some(target) = lists.iter().find(|l| l.name == list_name) else {
            // 列不存在（可能被改名了）——跳过，不阻断。
            return Ok(false);
        };
        // 已经在目标列，直接算成功（真实服务端不保证 no-op 挪列成功）。
        let cur_list = self.task_list_id(project_id, task_id);
        if !cur_list.is_empty() && cur_list == target.id {
            return Ok(true);
        }
        // 1) 按列名
        let by_name = json!({"taskId": task_id, "stageName": list_name, "projectId": project_id});
        if self.tb.call(&tool, by_name).is_ok() {
            return Ok(true);
        }
        // 2) 按列 id
        let by_id = json!({"taskId": task_id, "taskListId": target.id});
        if self.tb.call(&tool, by_id).is_ok() {
            return Ok(true);
        }
        let by_stage = json!({"taskId": task_id, "stageId": target.id, "projectId": project_id});
        Ok(self.tb.call(&tool, by_stage).is_ok())
    }

    // 取任务当前所在的看板列 id。
    //
    // task.query 不返回 stageId（fields 也不支持 stageId，传了报 unsupported），
    // 只有 project.task-query 的 TQL 会带 stageId。所以按 id 精确查一条：
    //   tql = "id = '<taskId>'"
    // 查不到返回空串（表示这个数据源没有看板列维度）。
    pub fn task_list_id(&mut self, project_id: &str, task_id: &str) -> String {
        let Ok(tool) = self.need("list_tasks", &self.map.list_tasks) else {
            return String::new();
        };
        let args = json!({
            "projectId": project_id,
            "tql": format!("id = '{task_id}'"),
            "pageSize": 5,
        });
        match self.tb.call(&tool, args) {
            Ok(res) => extract_list(&res, 3)
                .iter()
                .filter_map(parse_task)
                .find(|t| t.id == task_id)
                .map(|t| t.list_id)
                .unwrap_or_default(),
            Err(_) => String::new(),
        }
    }

    // 任务当前所在看板列的名字。两步查询合成一步，免得调用处嵌套借用。
    pub fn task_list_name(&mut self, project_id: &str, task_id: &str) -> String {
        let list_id = self.task_list_id(project_id, task_id);
        self.list_name_of(project_id, &list_id)
    }

    // 列 id -> 列名。查不到返回空串（表示数据源没有看板列维度）。
    pub fn list_name_of(&mut self, project_id: &str, list_id: &str) -> String {        if list_id.is_empty() {
            return String::new();
        }
        self.task_lists(project_id)
            .unwrap_or_default()
            .into_iter()
            .find(|l| l.id == list_id)
            .map(|l| l.name)
            .unwrap_or_default()
    }

    // ---- 任务动态 / 评论 ----

    // 读任务的评论（按时间正序）。
    pub fn read_comments(&mut self, task_id: &str) -> Result<Vec<CommentInfo>, String> {
        let tool = self
            .map
            .read_activity
            .clone()
            .ok_or("MCP 工具集里找不到任务动态工具（task.activity），读不到回复")?;
        let res = self
            .tb
            .call(&tool, json!({"taskId": task_id, "actions": "comment"}))?;
        let mut out: Vec<CommentInfo> = Vec::new();
        for item in extract_list(&res, 3) {
            let action = get_str(&item, &["action"]).unwrap_or_default();
            // actions 参数已经筛过，但 mock / 别家实现可能不认，再挡一次。
            if !action.is_empty() && action != "comment" {
                continue;
            }
            let id = get_str(&item, &["id", "_id"]).unwrap_or_default();
            let author = get_str(
                &item,
                &["creatorName", "creator", "creatorId", "author", "userId"],
            )
            .unwrap_or_default();
            let created = get_str(&item, &["createTime", "created", "updateTime"])
                .unwrap_or_default();
            let text = comment_text(&item);
            if text.is_empty() {
                continue;
            }
            // 分页/多次拉取可能重复，按评论 id 去重。
            if !id.is_empty() && out.iter().any(|c| c.id == id) {
                continue;
            }
            out.push(CommentInfo {
                id,
                author,
                created,
                text,
            });
        }
        Ok(out)
    }

    // 发评论。返回 (评论 id, 服务端时间戳)——时间戳用来给 tb reply 划「只读这之后」的界线。
    pub fn post_comment(
        &mut self,
        task_id: &str,
        md: &str,
    ) -> Result<(String, String), String> {
        let tool = self
            .map
            .comment
            .clone()
            .ok_or("MCP 工具集里找不到发评论工具（task.comment）")?;
        let res = self.tb.call(
            &tool,
            json!({"taskId": task_id, "content": md, "renderMode": "markdown"}),
        )?;
        let id = get_str(&res, &["id", "_id"]).unwrap_or_default();
        let ts = get_str(&res, &["createTime", "created", "updateTime"]).unwrap_or_default();
        Ok((id, ts))
    }

    // ---- 单任务读取 ----

    pub fn task_info(&mut self, task_id: &str) -> Result<TaskInfo, String> {
        let tool = self.need("get_task", &self.map.get_task)?;
        let res = self
            .tb
            .call_smart(&tool, &[("taskId", json!(task_id))])?;
        if let Some(t) = parse_task(&res) {
            if t.id == task_id {
                return Ok(t);
            }
        }
        for item in extract_list(&res, 3) {
            if let Some(t) = parse_task(&item) {
                if t.id == task_id {
                    return Ok(t);
                }
            }
        }
        Err(format!("查不到任务 {task_id} 的详情"))
    }

    pub fn task_project_id(&mut self, task_id: &str) -> Result<String, String> {
        let tool = self.need("get_task", &self.map.get_task)?;
        let res = self
            .tb
            .call_smart(&tool, &[("taskId", json!(task_id))])?;
        if let Some(p) = get_str(&res, &["projectId", "project_id"]) {
            return Ok(p);
        }
        for item in extract_list(&res, 3) {
            if let Some(p) = get_str(&item, &["projectId", "project_id"]) {
                return Ok(p);
            }
        }
        Err(format!("任务 {task_id} 上读不到 projectId"))
    }
}

// ---- 列任务查询 / 归位的共用辅助（都在本模块内，CLI 层只用下面的公开函数）----

// 批量读备注 + 父任务 id。project.task-query 不一定带 note/parentTaskId，
// 所以按 read_task_notes 的 30 个一批走 task.query；带 parentTaskId 的 fields
// 若被服务端拒（白名单不含该字段），退回只取 note，父 id 留空。
fn read_task_notes_with_parents(
    ctx: &mut Ctx,
    ids: &[String],
) -> Result<Vec<(String, String, String)>, String> {
    let mut out: Vec<(String, String, String)> = Vec::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let tool = ctx.need("get_task", &ctx.map.get_task)?;
    for chunk in ids.chunks(30) {
        let extended = json!({
            "taskId": chunk.join(","),
            "fields": ["taskId", "content", "note", "parentTaskId"],
        });
        let res = match ctx.tb.call(&tool, extended) {
            Ok(v) => v,
            Err(_) => ctx.tb.call(
                &tool,
                json!({"taskId": chunk.join(","), "fields": ["taskId", "content", "note"]}),
            )?,
        };
        for item in extract_list(&res, 3) {
            let id = get_str(&item, &["taskId", "id", "_id"]).unwrap_or_default();
            if id.is_empty() {
                continue;
            }
            let note = get_str(&item, &["note", "description", "body", "remark", "detail"])
                .unwrap_or_default();
            let parent = get_str(&item, &["parentTaskId", "parentId", "parent"])
                .unwrap_or_default();
            out.push((id, note, parent));
        }
    }
    Ok(out)
}

// 按工作流状态拉任务，同时把阶段表带回来（后面按状态名过滤要用）。
fn query_stage_tasks(
    ctx: &mut Ctx,
    project_id: &str,
    stage_name: &str,
) -> Result<(Vec<TaskInfo>, Vec<StageInfo>), String> {
    let stages = ctx.ensure_stages(project_id)?;
    let stage = ctx
        .find_stage(&stages, stage_name)
        .ok_or_else(|| format!("缺少「{stage_name}」阶段"))?
        .clone();
    let tasks = ctx.list_tasks(project_id, &stage)?;
    Ok((tasks, stages))
}

// 子任务 + skill/mem 用途任务都不算独立待办；parent 表来自 task.query 补查。
fn actionable_tasks(
    tasks: Vec<TaskInfo>,
    stages: &[StageInfo],
    parents: &std::collections::HashMap<String, String>,
) -> Vec<TaskInfo> {
    tasks
        .into_iter()
        .filter(|t| t.parent_task_id.trim().is_empty())
        .filter(|t| parents.get(&t.id).map(|p| p.trim().is_empty()).unwrap_or(true))
        .filter(|t| {
            let name = stages
                .iter()
                .find(|s| s.id == t.stage_id)
                .map(|s| s.name.as_str())
                .unwrap_or_default();
            !is_special_state(name)
        })
        .collect()
}

// 移列工具：优先配置映射，再按真实工具名后缀找（新版是 task.update-list）。
fn cached_move_tool(ctx: &Ctx) -> Option<String> {
    ctx.map.move_to_list.clone()
        .or_else(|| ctx.find_tool_suffix("task.update-list"))
        .or_else(|| ctx.find_tool_suffix("task.update-stage"))
}

// 只传缓存好的列 id，不再每条任务重查 task_lists。
// 列 id 为空（数据源没有看板列维度）视为无需移动。
fn move_task_to_list_cached(
    ctx: &mut Ctx,
    tool: &str,
    task_id: &str,
    project_id: &str,
    list_name: &str,
    list_id: &str,
    current_list_id: &str,
) -> Result<(), String> {
    if list_id.is_empty() || current_list_id == list_id {
        return Ok(());
    }
    let shapes = [
        json!({"taskId": task_id, "taskListId": list_id}),
        json!({"taskId": task_id, "stageId": list_id, "projectId": project_id}),
        json!({"taskId": task_id, "stageName": list_name, "projectId": project_id}),
    ];
    let mut last_err = String::new();
    for args in &shapes {
        match ctx.tb.call(tool, args.clone()) {
            Ok(_) => return Ok(()),
            Err(e) => last_err = e,
        }
    }
    Err(if last_err.is_empty() {
        format!("移列「{list_name}」失败：找不到可用工具")
    } else {
        last_err
    })
}

// 有界并发跑一批任务：每个 worker 一个 Ctx，列 id / 阶段 id 从外面传进来，
// 避免每条任务重查 task_lists。空队列不开线程。
fn run_task_batch<F>(
    store: &Store,
    items: Vec<TaskInfo>,
    workers: usize,
    job: F,
) -> Vec<String>
where
    F: Fn(&mut Ctx, &TaskInfo) -> Result<(), String> + Send + Sync,
{
    if items.is_empty() {
        return Vec::new();
    }
    let queue = std::sync::Arc::new(std::sync::Mutex::new(std::collections::VecDeque::from(items)));
    let errs = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let n = workers.clamp(1, 8).min(queue.lock().map(|q| q.len()).unwrap_or(1));
    std::thread::scope(|scope| {
        for _ in 0..n {
            let store = store.clone();
            let queue = std::sync::Arc::clone(&queue);
            let errs = std::sync::Arc::clone(&errs);
            let job = &job;
            scope.spawn(move || {
                let mut ctx = match Ctx::new(store, false) {
                    Ok(c) => c,
                    Err(e) => {
                        errs.lock().unwrap().push(format!("批量处理初始化失败: {e}"));
                        return;
                    }
                };
                loop {
                    let next = queue.lock().unwrap().pop_front();
                    let Some(task) = next else { break };
                    if let Err(e) = job(&mut ctx, &task) {
                        errs.lock().unwrap().push(format!("任务 {} 处理失败: {e}", task.id));
                    }
                }
            });
        }
    });
    errs.lock().map(|v| v.clone()).unwrap_or_default()
}


// 用户回 1 的统一收尾入口：活动 claim 走通用 finish，已解决的 claim 走显式升级。
pub fn close_claim(store: &Store, claim_id: &str) -> Result<Claim, String> {
    let claim = store
        .get_claim(claim_id)
        .ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))?;
    if claim.stage_to == STAGE_DONE {
        upgrade_done_to_closed(store, claim_id)
    } else {
        finish(store, claim_id, STAGE_CLOSED)
    }
}

// 已解决 -> 已完成：finish() 只收活动 claim，这里单独处理 done 的升级。
pub fn upgrade_done_to_closed(store: &Store, claim_id: &str) -> Result<Claim, String> {
    let claim = store
        .get_claim(claim_id)
        .ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))?;
    if claim.stage_to != STAGE_DONE {
        return Err(format!("任务当前阶段是 {}，不能从已解决升级", claim.stage_to));
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    let stages = ctx.ensure_stages(&claim.project_id)?;
    let stage = ctx
        .find_stage(&stages, STAGE_CLOSED)
        .ok_or("缺少「已完成」阶段")?
        .clone();
    let cur = ctx
        .task_info(&claim.task_id)
        .map(|t| t.stage_id)
        .unwrap_or_default();
    ctx.move_task_if_changed(&claim.task_id, &cur, &stage)?;
    if !ctx
        .move_to_list(
            &claim.task_id,
            &claim.project_id,
            &ctx.tb.cfg.tasklist_closed.clone(),
        )
        .unwrap_or(false)
    {
        eprintln!(
            "警告：没能把任务挪到看板列「{}」，状态已是「{}」，列请手动拖。",
            ctx.tb.cfg.tasklist_closed, STAGE_CLOSED
        );
    }
    store.set_claim_stage(claim_id, STAGE_CLOSED, "")?;
    sync_reply_field(&mut ctx, &claim, "");
    store.get_claim(claim_id).ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))
}

// 工作区短哈希：用当前 cwd 的路径做 key，让不同工作区的 sub 锁/标记互不撞。
// 不引依赖，用 std 的 DefaultHasher；取低 48 位，够区分且文件名短。
pub fn workspace_key() -> String {
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    cwd.hash(&mut h);
    format!("{:x}", h.finish() & 0xffff_ffff_ffff)
}

// sub 单例 key：工作区哈希 + agent，锁/标记都用它，天然按工作区分开。
pub fn sub_key(agent: &str) -> String {
    format!("{}-{}", workspace_key(), agent)
}

// 本工作区+本会话是否第一次挂裸 sub：只看标记文件，跟 claim/wait 痕迹无关。
// 这样即使工作区已有旧会话痕迹，新会话首次 sub 仍会清一次三列。
pub fn is_new_sub_session(store: &Store, key: &str) -> bool {
    !store.root.join("sub").join(format!("{key}.sub-init")).is_file()
}

pub fn mark_sub_session_initialized(store: &Store, key: &str) {
    let dir = store.root.join("sub");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join(format!("{key}.sub-init")), chrono::Local::now().to_rfc3339());
}

fn marker_task_path(root: &std::path::Path, task_id: &str) -> std::path::PathBuf {
    root.join("mail").join(format!("{task_id}.task"))
}

// ask 时落盘 task_id -> project_id。用户回信可能不保留原文链接，
// 无本地领取记录时回 1 仍靠这个映射定位任务。只用 task_id，不做 clm 兼容。
pub fn save_marker_task(store: &Store, task_id: &str, project_id: &str) {
    let p = marker_task_path(&store.root, task_id);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(p, format!("{task_id}\n{project_id}\n"));
}

fn load_marker_task(store: &Store, task_id: &str) -> Option<String> {
    let s = std::fs::read_to_string(marker_task_path(&store.root, task_id)).ok()?;
    let mut lines = s.lines();
    let mapped = lines.next()?.trim().to_string();
    let project_id = lines.next()?.trim().to_string();
    if mapped.is_empty() || project_id.is_empty() {
        None
    } else {
        Some(project_id)
    }
}

// 无本地领取记录时，按 `[TB <task_id>]` marker 或邮件任务链接定位任务，
// 把远端「已解决」升级为「已完成」。只改远端，不做旧 clm/claim 映射。
pub fn close_done_task_by_task_id(
    store: &Store,
    task_id: &str,
    raw: &str,
) -> Result<String, String> {
    let task_id = if task_id.trim().is_empty() {
        extract_task_url_id(raw).ok_or_else(|| "邮件回复里找不到任务链接。".to_string())?
    } else {
        task_id.trim().to_string()
    };
    let mut ctx = Ctx::new(store.clone(), false)?;
    let info = ctx.task_info(&task_id)?;
    let project_id = load_marker_task(store, &task_id)
        .or_else(|| ctx.task_project_id(&task_id).ok())
        .unwrap_or_default();
    let stages = ctx.ensure_stages(&project_id)?;
    let stage_name = stages
        .iter()
        .find(|s| s.id == info.stage_id)
        .map(|s| s.name.as_str())
        .unwrap_or_default();
    if stage_name != STAGE_DONE {
        return Err(format!("任务 {task_id} 当前状态是 {stage_name}，不是已解决，不升级"));
    }
    let cfg = ctx.tb.cfg.clone();
    let done_list = ctx
        .task_lists(&project_id)?
        .into_iter()
        .find(|l| l.name == cfg.tasklist_done)
        .map(|l| l.id)
        .unwrap_or_default();
    let in_done_list = done_list.is_empty() || ctx.task_list_id(&project_id, &task_id) == done_list;
    if !in_done_list {
        return Err(format!("任务 {task_id} 不在「{}」列，不升级", cfg.tasklist_done));
    }
    let closed = ctx
        .find_stage(&stages, STAGE_CLOSED)
        .cloned()
        .ok_or("缺少「已完成」阶段")?;
    ctx.move_task_if_changed(&task_id, &info.stage_id, &closed)?;
    let _ = ctx.move_to_list(&task_id, &project_id, &cfg.tasklist_closed);
    Ok(task_id)
}

// 从原始邮件正文/主题里找任务链接。clean_reply 会把「链接：https://…」当引用噪声
// 剥掉，claimless 回 1 不能用清理后的文本定位任务，必须看 raw body。
fn extract_task_url_id(text: &str) -> Option<String> {
    let prefix = "https://www.teambition.com/task/";
    let mut rest = text;
    while let Some(pos) = rest.find(prefix) {
        let after = &rest[pos + prefix.len()..];
        let id: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if !id.is_empty() {
            return Some(id);
        }
        rest = after;
    }
    None
}

pub fn finish(store: &Store, claim_id: &str, to_stage: &str) -> Result<Claim, String> {
    let mut ctx = Ctx::new(store.clone(), false)?;
    let claims = store.load_claims();
    let claim = claims
        .iter()
        .find(|c| c.claim_id == claim_id)
        .cloned()
        .ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))?;
    if !claim.active() {
        return Err(format!(
            "任务当前阶段是 {}，不能重复结束",
            claim.stage_to
        ));
    }
    let stages = ctx.ensure_stages(&claim.project_id)?;
    let stage = ctx
        .find_stage(&stages, to_stage)
        .ok_or(format!("缺少「{to_stage}」阶段"))?
        .clone();
    let cur = ctx
        .task_info(&claim.task_id)
        .map(|t| t.stage_id)
        .unwrap_or_default();
    ctx.move_task_if_changed(&claim.task_id, &cur, &stage)?;
    // 收尾也挪列：已解决 -> 列4，关闭 -> 列5。失败只警告。
    let cfg = ctx.tb.cfg.clone();
    let target_list = if to_stage == STAGE_CLOSED {
        cfg.tasklist_closed.clone()
    } else {
        cfg.tasklist_done.clone()
    };
    if !ctx
        .move_to_list(&claim.task_id, &claim.project_id, &target_list)
        .unwrap_or(false)
    {
        eprintln!(
            "警告：没能把任务挪到看板列「{target_list}」，状态已是「{to_stage}」，列请手动拖。"
        );
    }
    store.set_claim_stage(claim_id, to_stage, "")?;
    // 收尾了就别留着「待回复」内容，否则手机端会以为还有球在你那边。
    sync_reply_field(&mut ctx, &claim, "");
    store.get_claim(claim_id).ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))
}

// 批量收尾的收集规则：只收指定列 + 非 skill/mem 工作流状态的普通任务。
fn bulk_close_task_ids(
    lists: &[crate::tools::ListInfo],
    stages: &[crate::tools::StageInfo],
    tasks: &[crate::tools::TaskInfo],
    list_names: &[&str],
) -> Vec<String> {
    let skip_states = [SKILL_STATE, MEMORY_STATE];
    let list_ids: Vec<&str> = lists
        .iter()
        .filter(|l| list_names.contains(&l.name.as_str()))
        .map(|l| l.id.as_str())
        .collect();
    tasks
        .iter()
        .filter(|t| list_ids.contains(&t.list_id.as_str()))
        .filter(|t| {
            let name = stages
                .iter()
                .find(|s| s.id == t.stage_id)
                .map(|s| s.name.as_str())
                .unwrap_or_default();
            !skip_states.contains(&name)
        })
        .map(|t| t.id.clone())
        .collect()
}

// 批量收尾：裸 sub 首次启动时，把指定看板列里的普通任务统一转到已完成。
// 这是启动瞬间的一次性行为，不参与每轮监听；失败只记消息，不影响继续监听。
pub fn close_tasks_in_lists(
    store: &Store,
    project_id: &str,
    list_names: &[&str],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut ctx = match Ctx::new(store.clone(), false) {
        Ok(c) => c,
        Err(e) => return vec![format!("批量收尾跳过（Ctx 失败）: {e}")],
    };
    let lists = match ctx.task_lists(project_id) {
        Ok(l) => l,
        Err(e) => return vec![format!("批量收尾 {project_id} 取看板列失败: {e}")],
    };
    let stages = match ctx.ensure_stages(project_id) {
        Ok(s) => s,
        Err(e) => return vec![format!("批量收尾 {project_id} 取阶段失败: {e}")],
    };
    let Some(closed) = ctx.find_stage(&stages, STAGE_CLOSED).cloned() else {
        return vec![format!("批量收尾 {project_id} 失败: 缺少「{STAGE_CLOSED}」阶段")];
    };
    let mut tasks = Vec::new();
    for name in list_names {
        let Some(list) = lists.iter().find(|l| l.name == *name) else {
            continue;
        };
        match ctx.list_tasks_in_list(project_id, &list.id) {
            Ok(found) => tasks.extend(found),
            Err(e) => out.push(format!("批量收尾 {project_id} 列「{name}」失败: {e}")),
        }
    }
    let task_ids = bulk_close_task_ids(&lists, &stages, &tasks, list_names);
    for task in tasks.iter().filter(|t| task_ids.contains(&t.id)) {
        match ctx.move_task_if_changed(&task.id, &task.stage_id, &closed) {
            Ok(()) => out.push(format!("批量收尾 {}（{}）→ {STAGE_CLOSED}", task.id, task.title)),
            Err(e) => out.push(format!("批量收尾 {}（{}）失败: {e}", task.id, task.title)),
        }
    }
    out
}

// ---- 外部收尾判定 ----
//
// 规则（用户 2026-10-25 定）：会话只有两种终点——
//   ① 完成：agent 跑 tb done/close，或用户在网页把状态改成 已解决/已完成、把任务拖到列4/列5；
//   ② 被迫结束：会话断开（心跳超时/进程被杀）→ 退回 未完成 + 列1。
// 除这两种外，会话一直 running/waiting，不自动结束。
//
// 关键：被①（用户手动收尾）完成的任务，绝不能又被②回收回列1。所以回收前必须先判定。

// 纯判定：给定任务当前的工作流状态名 + 看板列名，是否已被「外部」完成。
// 返回 Some("closed") / Some("done") / None。列名（中文状态名）优先于状态名——
// 用户可能只拖了列没改状态。可单测，不碰网络。
pub fn external_done_by(
    stage_name: &str,
    list_name: &str,
    cfg: &crate::config::Config,
) -> Option<&'static str> {
    if list_name == cfg.tasklist_closed {
        return Some("closed");
    }
    if list_name == cfg.tasklist_done {
        return Some("done");
    }
    if stage_name == STAGE_CLOSED {
        return Some("closed");
    }
    if stage_name == STAGE_DONE {
        return Some("done");
    }
    None
}

// 网络版：读任务当前的列名 + 状态名，套 external_done_by。查不到返回 None（宁可漏判也不误判）。
// 状态名一起回传：列5 + 状态还没到「已完成」时，要先收子任务再收父任务。
fn external_done_state(
    ctx: &mut Ctx,
    project_id: &str,
    task_id: &str,
) -> Option<(String, &'static str)> {
    let cfg = ctx.tb.cfg.clone();
    let info = ctx.task_info(task_id).ok()?;
    // 用 task_list_name（走 list_tasks + tql）读列名，不用 task_info().list_id：
    // get_task 的 list_id 常为空，导致拖到终态列判不出来（实测 show 能读列、reap 漏判）。
    let list_name = ctx.task_list_name(project_id, task_id);
    let stage_name = if info.stage_id.is_empty() {
        String::new()
    } else {
        ctx.ensure_stages(project_id)
            .ok()
            .and_then(|st| st.into_iter().find(|s| s.id == info.stage_id))
            .map(|s| s.name)
            .unwrap_or_default()
    };
    let done = external_done_by(&stage_name, &list_name, &cfg)?;
    Some((stage_name, done))
}

// 纯判定：claim-less 终态列里的任务，工作流状态是否落后、需要同步。
// 终态列 + 非终态状态 -> 该列对应的终态（Some("done")/Some("closed")）；
// 终态列 + 已是终态、或非终态列 -> None（不动）。复用 external_done_by 的判定口径：
// 列名优先于状态名，所以「列4 + 待回复」判 done、「列5 + 待回复」判 closed。
// 注意 caller 必须确认「已在终态列」——这里只看列名，列为空时状态终态会误命中，
// 所以 claim-less 路径调用时 list_name 用的是该任务实际所在列（必非空）。
fn claimless_stage_fix(
    stage_name: &str,
    list_name: &str,
    cfg: &crate::config::Config,
) -> Option<&'static str> {
    let in_terminal_list = list_name == cfg.tasklist_done || list_name == cfg.tasklist_closed;
    if !in_terminal_list {
        return None;
    }
    // 列5=已完成优先于状态：列5 + 已解决也要升级成已完成（列归位场景）。
    if list_name == cfg.tasklist_closed && stage_name != STAGE_CLOSED {
        return Some("closed");
    }
    // 其它终态状态不动（幂等；列4+已解决不该被写成已完成）。
    if stage_name == STAGE_DONE || stage_name == STAGE_CLOSED {
        return None;
    }
    external_done_by(stage_name, list_name, cfg)
}

// 列5 + 状态未到「已完成」的 lead：服务端不允许父任务终态还有活动子任务，
// 先把挂在它名下的子任务收尾（复用回 1 的口径），再由调用方把 lead 自己转已完成。
// claim-less：终态列（列4/列5）里可能躺着状态没跟上的任务（典型：tba ask -q
// 自动建的 task，没 claim、被拖进终态列后状态还停在「待回复」）。
// 只同步工作流状态到该列对应的终态，不写备注、不新建 claim、不碰其他字段。
// 活动 claim 的任务跳过——那些由上面的 active 分支统一收尾，别两处抢。
fn reap_claimless_terminal(store: &Store, project_ids: &[String], out: &mut Vec<String>) {
    for project_id in project_ids {
        let mut ctx = match Ctx::new(store.clone(), false) {
            Ok(c) => c,
            Err(e) => {
                out.push(format!("claim-less 状态扫描跳过（Ctx 失败）: {e}"));
                return;
            }
        };
        let cfg = ctx.tb.cfg.clone();
        let lists = match ctx.task_lists(project_id) {
            Ok(l) => l,
            Err(e) => {
                out.push(format!("claim-less 状态扫描 {project_id} 取看板列失败: {e}"));
                continue;
            }
        };
        let terminal: Vec<&crate::tools::ListInfo> = lists
            .iter()
            .filter(|l| l.name == cfg.tasklist_done || l.name == cfg.tasklist_closed)
            .collect();
        if terminal.is_empty() {
            continue;
        }
        let stages = match ctx.ensure_stages(project_id) {
            Ok(s) => s,
            Err(e) => {
                out.push(format!("claim-less 状态扫描 {project_id} 取阶段失败: {e}"));
                continue;
            }
        };
        for list in terminal {
            let tasks = match ctx.list_tasks_in_list(project_id, &list.id) {
                Ok(t) => t,
                Err(e) => {
                    out.push(format!(
                        "claim-less 状态扫描 {project_id} 列「{}」失败: {e}",
                        list.name
                    ));
                    continue;
                }
            };
            for task in tasks {
                // claim 台账已退役：终态列里的任务一律按 Teambition 状态 + 看板列判断。
                let stage_name = stages
                    .iter()
                    .find(|s| s.id == task.stage_id)
                    .map(|s| s.name.as_str())
                    .unwrap_or_default();
                let Some(fix) = claimless_stage_fix(stage_name, &list.name, &cfg) else {
                    continue;
                };
                let target = if fix == "closed" { STAGE_CLOSED } else { STAGE_DONE };
                let Some(to) = ctx.find_stage(&stages, target).cloned() else {
                    out.push(format!(
                        "claim-less 状态同步 {} 失败: 缺少「{target}」阶段",
                        task.id
                    ));
                    continue;
                };
                match ctx.move_task_if_changed(&task.id, &task.stage_id, &to) {
                    Ok(()) => out.push(format!(
                        "已同步 claim-less 任务 {}（{}）状态：{stage_name} → {target}",
                        task.id, task.title
                    )),
                    Err(e) => out.push(format!("claim-less 状态同步 {} 失败: {e}", task.id)),
                }
            }
        }
    }
}

// tba sub 常驻监听每轮扫一遍所有活动 claim：用户把任务拖进列4/列5（或改状态为
// 已解决/已完成）就是明确收尾信号。直接 finish 收尾（列4→done / 列5→closed），
// 清掉 waits 握手让聚合器不再监听，不用再等用户回 1。只碰真的被外部收尾的，
// 已收尾/没被拖的都不动；单条失败只记消息，不影响其他任务。
// 另外扫一遍终态列里没 claim 的任务：状态没跟上就同步（见 reap_claimless_terminal）。
pub fn reap_external_done(store: &Store) -> Vec<String> {
    let mut out = Vec::new();
    // claim 台账已退役：外部收尾只看当前目录绑定项目的 Teambition 终态列 + 状态。
    // 没有绑定就跳过 network 扫描（单测纯函数照跑）。
    let project_ids: Vec<String> = crate::ops::read_project_binding()
        .filter(|p| !p.is_empty())
        .into_iter()
        .collect();

    reap_claimless_terminal(store, &project_ids, &mut out);
    out
}

// ---- 接单 / 提问 / 继续 / 放弃 / 回收 ----
//
// 这是「任务跟着会话走」的核心状态机。两个维度组合出五种局面：
//
//   状态(tfs)   看板列   含义
//   未完成      列1      队列里，没人接
//   进行中      列2      agent 正在干
//   待回复      列3      agent 已提问，球在用户这边（未完成）
//   已解决/已完成  列4/5    收尾
//   未完成      列1      会话异常断开，已退回队列
//
// 关键约束：
//   1. claim 必须是「列1 + 未完成」双过滤。待回复虽然已独立成状态，
//      但双过滤仍保留：防止有人手动把「未完成」任务拖到列1 之外再被领走。
//   2. waiting 状态永不参与心跳超时——用户可能隔一天才回。
//   3. 只有 running 且心跳超时才判定「会话断开」并回滚。

// ---- 对外任务 API：以 Teambition task_id 为主键，agent 可见文案不再出现 claim_id ----

/// 查项目里所有状态=「未完成」的独立任务（分页查全部）。
/// 排除 parentTaskId 非空的子任务，以及 skill / mem 用途状态。
/// note 走 task.query 批量补读；读不到时退回列表接口自带的 content 字段。
pub fn list_unfinished_tasks(store: &Store, project_id: &str) -> Result<Vec<UnfinishedTask>, String> {
    let mut ctx = Ctx::new(store.clone(), false)?;
    let (tasks, stages) = query_stage_tasks(&mut ctx, project_id, STAGE_TODO)?;
    let ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
    let mut parents = std::collections::HashMap::new();
    let mut notes = std::collections::HashMap::new();
    if let Ok(rows) = read_task_notes_with_parents(&mut ctx, &ids) {
        for (id, note, parent) in rows {
            parents.insert(id.clone(), parent);
            notes.insert(id, note);
        }
    }
    Ok(actionable_tasks(tasks, &stages, &parents)
        .into_iter()
        .map(|t| UnfinishedTask {
            note: notes.get(&t.id).cloned().unwrap_or_else(|| t.content.clone()),
            id: t.id,
            title: t.title,
        })
        .collect())
}

/// 状态是「未完成」但看板列不在「未完成」的任务，移回该列。
/// 列 id 只查一次；返回给人看的诊断消息，空 vec = 不用动且没失败。
pub fn normalize_unfinished_lists(store: &Store, project_id: &str) -> Vec<String> {
    let mut msgs = Vec::new();
    let mut ctx = match Ctx::new(store.clone(), false) {
        Ok(c) => c,
        Err(e) => return vec![format!("未完成列表归位跳过（Ctx 失败）：{e}")],
    };
    let (tasks, stages) = match query_stage_tasks(&mut ctx, project_id, STAGE_TODO) {
        Ok(v) => v,
        Err(e) => return vec![format!("未完成列表归位 {project_id} 查任务失败: {e}")],
    };
    let ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
    let mut parents = std::collections::HashMap::new();
    if let Ok(rows) = read_task_notes_with_parents(&mut ctx, &ids) {
        for (id, _, parent) in rows {
            parents.insert(id, parent);
        }
    }
    let tasks = actionable_tasks(tasks, &stages, &parents);
    let cfg = ctx.tb.cfg.clone();
    let lists = match ctx.task_lists(project_id) {
        Ok(l) => l,
        Err(e) => return vec![format!("未完成列表归位 {project_id} 查看板列失败: {e}")],
    };
    let Some(target) = lists.iter().find(|l| l.name == cfg.tasklist_queue) else {
        return vec![format!("找不到看板列「{}」，跳过归位", cfg.tasklist_queue)];
    };
    let Some(tool) = cached_move_tool(&ctx) else {
        return vec!["找不到移列工具（task.update-list / task.update-stage），跳过归位".to_string()];
    };
    let list_id = target.id.clone();
    let mut moved = 0;
    for t in tasks.iter().filter(|t| t.list_id != list_id) {
        match move_task_to_list_cached(
            &mut ctx, &tool, &t.id, project_id, &cfg.tasklist_queue, &list_id, &t.list_id,
        ) {
            Ok(()) => moved += 1,
            Err(e) => msgs.push(format!("任务 {} 移回「{}」列失败: {e}", t.id, cfg.tasklist_queue)),
        }
    }
    if moved > 0 {
        msgs.insert(0, format!("已把 {moved} 条未完成任务移回「{}」列", cfg.tasklist_queue));
    }
    msgs
}

/// 当前项目所有「已解决」任务进「已完成」列。
/// 沿用回 1 的 finish 语义：状态也从「已解决」升级成「已完成」。
/// 列 id 只查一次，写操作走 4 个 worker 有界并发；返回诊断消息，空 vec = 没失败。
pub fn close_done_tasks_to_closed_list(store: &Store, project_id: &str) -> Vec<String> {
    let mut ctx = match Ctx::new(store.clone(), false) {
        Ok(c) => c,
        Err(e) => return vec![format!("批量关闭跳过（Ctx 失败）：{e}")],
    };
    let (tasks, stages) = match query_stage_tasks(&mut ctx, project_id, STAGE_DONE) {
        Ok(v) => v,
        Err(e) => return vec![format!("批量关闭 {project_id} 查任务失败: {e}")],
    };
    let ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
    let mut parents = std::collections::HashMap::new();
    if let Ok(rows) = read_task_notes_with_parents(&mut ctx, &ids) {
        for (id, _, parent) in rows {
            parents.insert(id, parent);
        }
    }
    let tasks = actionable_tasks(tasks, &stages, &parents);
    if tasks.is_empty() {
        return Vec::new();
    }
    let cfg = ctx.tb.cfg.clone();
    let lists = match ctx.task_lists(project_id) {
        Ok(l) => l,
        Err(e) => return vec![format!("批量关闭 {project_id} 查看板列失败: {e}")],
    };
    let Some(target) = lists.iter().find(|l| l.name == cfg.tasklist_closed) else {
        return vec![format!("找不到看板列「{}」，任务状态未改、列也未移", cfg.tasklist_closed)];
    };
    let Some(tool) = cached_move_tool(&ctx) else {
        return vec!["找不到移列工具（task.update-list / task.update-stage），跳过批量关闭".to_string()];
    };
    let Some(done_stage) = ctx.find_stage(&stages, STAGE_DONE).cloned() else {
        return vec![format!("缺少「{STAGE_DONE}」阶段，跳过批量关闭")];
    };
    let Some(closed_stage) = ctx.find_stage(&stages, STAGE_CLOSED).cloned() else {
        return vec![format!("缺少「{STAGE_CLOSED}」阶段，跳过批量关闭")];
    };
    let list_id = target.id.clone();
    let list_name = cfg.tasklist_closed.clone();
    let pid = project_id.to_string();
    let job = move |c: &mut Ctx, t: &TaskInfo| -> Result<(), String> {
        c.move_task_if_changed(&t.id, &done_stage.id, &closed_stage)?;
        move_task_to_list_cached(c, &tool, &t.id, &pid, &list_name, &list_id, &t.list_id)
    };
    run_task_batch(store, tasks, 4, job)
}

/// 子任务标题前缀：用 tag（a1: …）；标题已带 aN:/lead: 前缀就不重复加。
fn subtask_title(title: &str, tag: &str) -> String {
    let title = title.trim();
    if tag.is_empty() { return title.to_string() }
    let already_tagged = title.split_once(':')
        .map(|(head, _)| head.trim() == "lead" || is_agent_tag(head.trim()))
        .unwrap_or(false);
    if already_tagged { title.to_string() } else { format!("{tag}: {title}") }
}

/// 派活同步：Teambition 子任务 = 一个 subagent。每次 dispatch 都把标题、状态/看板列、
/// 备注同步到远端；本地 brief 文件仍保留，bridge 用它注入完整简报。
fn sync_dispatch_subtask(
    store: &Store,
    project: &str,
    task_id: &str,
    title: &str,
    brief: &str,
) -> Result<(), String> {
    let mut ctx = Ctx::new(store.clone(), false)?;
    let stages = ctx.ensure_stages(project)?;
    let doing = ctx
        .find_stage(&stages, STAGE_DOING)
        .ok_or_else(|| "缺少「进行中」阶段".to_string())?
        .clone();
    let cur = ctx.task_info(task_id).map(|t| t.stage_id).unwrap_or_default();
    ctx.move_task_if_changed(task_id, &cur, &doing)?;
    let cfg = ctx.tb.cfg.clone();
    if !cfg.tasklist_claim.trim().is_empty() {
        let _ = ctx.move_to_list(task_id, project, &cfg.tasklist_claim);
    }
    ctx.update_task_content(task_id, title, "")?;
    ctx.write_task_note(task_id, brief)?;
    Ok(())
}

/// 同 tag 复用任务时也要覆盖 brief：原子派活下 bridge 直接读这个文件，
/// 不刷新就会把上一次的简报派给新 subagent。
fn refresh_brief_for_reuse(store: &Store, project: &str, task_id: &str, title: &str, text: &str) -> Result<(), String> {
    let claim = Claim {
        claim_id: String::new(),
        task_id: task_id.to_string(),
        task_name: title.to_string(),
        project_id: project.to_string(),
        stage_from: STAGE_DOING.into(),
        stage_to: STAGE_DOING.into(),
        agent: String::new(),
        cwd: ".".into(),
        created_at: String::new(),
        updated_at: String::new(),
        note: String::new(),
        last_note: String::new(),
        heartbeat_at: String::new(),
        tasklist_from: String::new(),
        question: String::new(),
    };
    let skills = cached_skills(store, project);
    let brief = subagent_brief(store, &claim, text, &skills);
    if let Err(e) = write_local_brief(task_id, &brief) {
        eprintln!("⚠ 复用任务 {task_id} 的简报刷新失败（bridge 会读到旧简报）: {e}");
    }
    sync_dispatch_subtask(store, project, task_id, title, &brief)
}

/// 复用旧 aN 任务时把父子关系迁到当前会话的 lead。
/// 远端改父失败也记本地 parentTaskId，保证 lead 回 1 按当前父子关系收尾。
fn reparent_reused_subtask(store: &Store, task_id: &str, lead_task_id: &str) {
    let remote = (|| -> Result<(), String> {
        let mut ctx = Ctx::new(store.clone(), false)?;
        ctx.update_task_parent(task_id, lead_task_id)
    })();
    if let Err(e) = remote {
        eprintln!("⚠ 复用任务 {task_id} 改父到 {lead_task_id} 失败: {e}");
    }
    record_local_parent(store, task_id, lead_task_id);
}

// fresh 派活护栏：同 tag 在当前 lead 下已有活动子任务时返回其 task_id。
// 用本地 parent 映射判“属于当前 lead”，claim/task-state 判“仍活动”。
fn active_child_task_id_for_tag_under_lead(
    store: &Store,
    project_id: &str,
    tag: &str,
    lead_task_id: &str,
    session_id: &str,
) -> Option<String> {
    let b = store.tag_binding_for_session(tag, session_id)?;
    let id = b.task_id.trim();
    if id.is_empty() {
        return None;
    }
    let st = store.task_state(id)?;
    if st.parent.trim() != lead_task_id {
        return None;
    }
    if !st.session.is_empty()
        || !st.ask_at.is_empty()
        || st.collect_staged
        || st.collect_reported
    {
        return Some(id.to_string());
    }
    if let Some(c) = find_active_claim_by_tag(store, project_id, tag) {
        if c.task_id == id {
            return Some(id.to_string());
        }
    }
    if store.active_claims().iter().any(|c| c.task_id == id && c.active()) {
        return Some(id.to_string());
    }
    None
}

/// 直接建任务：状态「进行中」+ 看板列「进行中」，tag 写进 claim.note 首行。
/// tag 用 aN（a1/a2/…）；兼容读取老写法 agent-N；同 tag 已有活动任务就直接复用。
/// 显式 --tag / 续派同一个子代理：沿用同 tag 已绑定的 task_id。
pub fn task_new(store: &Store, project: &str, title: &str, text: &str, tag: &str) -> Result<TaskRef, String> {
    task_new_impl(store, project, title, text, tag, true, None)
}

/// 显式会话版：tba_dispatch 透传发起会话时用它建任务并落绑定。
pub fn task_new_for_session(
    store: &Store,
    project: &str,
    title: &str,
    text: &str,
    tag: &str,
    session_id: Option<&str>,
) -> Result<TaskRef, String> {
    task_new_impl(store, project, title, text, tag, true, session_id)
}

/// 新建子代理（自动分配的 aN）：哪怕旧会话用过同一个 aN，也建新任务并覆盖绑定，
/// 不复用旧会话的 task_id，保证本会话 lead / 子任务的 task_id/session_id 绑定正确。
pub fn task_new_fresh(store: &Store, project: &str, title: &str, text: &str, tag: &str) -> Result<TaskRef, String> {
    task_new_impl(store, project, title, text, tag, false, None)
}

fn task_new_impl(
    store: &Store,
    project: &str,
    title: &str,
    text: &str,
    tag: &str,
    reuse_existing: bool,
    session_override: Option<&str>,
) -> Result<TaskRef, String> {
    let mut tag = tag.trim().to_string();
    if !tag.is_empty() && !is_agent_tag(&tag) {
        return Err(format!("tag 必须是 aN（a1/a2/…），收到「{tag}」"));
    }

    // task new（派活）联动当前会话绑定的 lead：按 task id 拉回「进行中」+ 列「进行中」，
    // 哪怕它原本在「已完成」列也照常流转；只动这一条，不碰新派的子任务。
    let current_sid = binding_session(session_override);
    let lead_task_id = lead_task_id_for_parent_for_session(store, project, &current_sid)?;
    if let Err(e) = sync_lead_stage_by_task_id_for_session(
        store, project, &lead_task_id, STAGE_DOING, &current_sid,
    ) {
        eprintln!("⚠ lead 任务状态/看板列联动失败（{lead_task_id}）: {e}");
    }

    // fresh（省略 --tag）：tag 号在当前 lead 下已经有活动子任务就自动跳号。
    // 显式 --tag 是“续派同一个子代理”，不走这里，仍复用旧 task_id。
    if !reuse_existing && !tag.is_empty() {
        let mut n = agent_tag_number(&tag).unwrap_or(1);
        while active_child_task_id_for_tag_under_lead(store, project, &tag, &lead_task_id, &current_sid).is_some() {
            n += 1;
            if n > 999 {
                return Err("本会话 a1..a999 都已占用；请显式 --tag aN 续派或先清理旧任务".to_string());
            }
            tag = format!("a{n}");
        }
    }

    // 显式续派：只复用本会话同 tag 的任务；别的会话用过 a1 不占用本会话的 a1。
    if reuse_existing && !tag.is_empty() {
        if let Some(b) = store.tag_binding_for_session(&tag, &current_sid) {
            let id = b.task_id.trim();
            if !id.is_empty() {
                let project_id = if b.project_id.trim().is_empty() { project.to_string() } else { b.project_id.clone() };
                let title = subtask_title(title, &tag);
                reparent_reused_subtask(store, id, &lead_task_id);
                store.set_tag_binding(&tag, id, current_sid.trim(), &project_id)
                    .unwrap_or_else(|e| eprintln!("⚠ 更新 tag {tag} 的 session 绑定失败: {e}"));
                refresh_brief_for_reuse(store, &project_id, id, &title, text)?;
                return Ok(TaskRef {
                    task_id: id.to_string(),
                    title,
                    project_id,
                    tag,
                });
            }
        }
    }
    let agent = if tag.is_empty() { current_agent() } else { tag.clone() };
    // 子任务挂在**当前 session_id 对应**的 lead 任务下（前面已按绑定拉回进行中）。
    let title = subtask_title(title, &tag);
    // 简报走本地文件通道，不再写进 Teambition 备注（备注回归纯报告槽）：
    // 建任务时 note 留空，完整简报由下面的 write_local_brief 落到 data/briefs/<task_id>.md。
    let started = start_with_parent(store, project, &title, "", &agent, &lead_task_id, true)?;
    apply_agent_tag(store, &started.claim, &tag)?;
    // claim 台账可能被清理，aN -> task_id 另写独立映射；tba ask <aN> 只认这份。
    record_task_tag_binding_for_session(
        store, &tag, &started.claim.task_id, &started.claim.project_id, Some(&current_sid),
    );
    // 不再回读 claim 台账：start_with_parent 返回的临时 Claim 已带全套字段。
    let claim = started.claim;
    let skills = cached_skills(store, project);
    let brief = subagent_brief(store, &claim, text, &skills);
    // 覆盖写：同 task_id 再派活时新简报直接盖掉旧的；失败只告警，不阻断建任务。
    if let Err(e) = write_local_brief(&claim.task_id, &brief) {
        eprintln!("⚠ 简报写入本地 brief 文件失败（派活会被 bridge 拦）: {e}");
    }
    sync_dispatch_subtask(store, project, &claim.task_id, &title, &brief)?;
    Ok(TaskRef {
        task_id: claim.task_id,
        title: claim.task_name,
        project_id: claim.project_id,
        tag,
    })
}

/// 按 task_id 直接把任务改成「已完成」并移进「已完成」列；不依赖本地 claim。
pub fn task_complete(store: &Store, task_id: &str) -> Result<TaskRef, String> {
    let task_id = parse_task_ref(task_id);
    if task_id.is_empty() {
        return Err("task_id 不能为空。用法: tba task complete <task_id>".to_string());
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    let info = ctx.task_info(&task_id)?;
    let project_id = ctx
        .task_project_id(&task_id)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("任务 {task_id} 上读不到 projectId"))?;
    let stages = ctx.ensure_stages(&project_id)?;
    let closed = ctx
        .find_stage(&stages, STAGE_CLOSED)
        .ok_or("缺少「已完成」阶段")?
        .clone();
    ctx.move_task_if_changed(&task_id, &info.stage_id, &closed)?;
    let cfg = ctx.tb.cfg.clone();
    if !ctx
        .move_to_list(&task_id, &project_id, &cfg.tasklist_closed)
        .unwrap_or(false)
    {
        eprintln!("警告：任务 {task_id} 已改成「已完成」，但没能挪到列「{}」，请手动拖。", cfg.tasklist_closed);
    }
    // 本地有 claim 就同步收尾，避免台账里还挂着一条 running。
    if let Some(c) = store.find_active_claim(&task_id) {
        let _ = store.set_claim_stage(&c.claim_id, STAGE_CLOSED, "");
        store.wait_drop(&c.task_id);
    }
    Ok(TaskRef {
        task_id,
        title: info.title,
        project_id,
        tag: String::new(),
    })
}

// 新 lead 会话开始时整表清空 task-state.json（旧水位/session 绑定一律作废）。
// 本地 parentTaskId 映射跟会话无关，清完再写回去，别把子任务的父子关系弄丢。
fn clear_stale_task_state(store: &Store) {
    let parents: Vec<(String, String)> = store
        .load_task_states()
        .into_iter()
        .filter(|(_, s)| !s.parent.is_empty())
        .map(|(id, s)| (id, s.parent))
        .collect();
    if let Err(e) = store.clear_task_states() {
        eprintln!("⚠ 清空 task-state 失败（旧水位可能还在）: {e}");
        return;
    }
    for (id, parent) in parents {
        if let Err(e) = store.update_task_state(&id, |s| s.parent = parent) {
            eprintln!("⚠ 恢复本地 parentTaskId 映射失败（{id}）: {e}");
        }
    }
}

/// lead 任务标题：固定用本次 DSH_SESSION_ID，绝不回落 agent/项目名。
/// find_active_lead 只按 `lead:` 前缀匹配，标题内容用于展示与冲突去重。
pub(crate) fn lead_title_for(sid: &str) -> String {
    format!("lead: {}", sid.trim())
}

pub(crate) fn lead_title() -> String {
    let sid = std::env::var("DSH_SESSION_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    lead_title_for(&sid)
}

/// 本地绑定用的会话：显式透传优先，其次 env，最后回落 tba hello 的 agent 名。
fn binding_session(session_override: Option<&str>) -> String {
    let explicit = session_override.unwrap_or("").trim();
    if !explicit.is_empty() { return explicit.to_string() }
    let env = std::env::var("DSH_SESSION_ID").unwrap_or_default();
    let env = env.trim();
    if !env.is_empty() { return env.to_string() }
    current_agent()
}

/// wake/dispatch 用的 DSH 会话：只认显式 sid 或 env，绝不拿 hello 名冒充会话 id。
fn dispatch_session_id(session_override: Option<&str>) -> String {
    let explicit = session_override.unwrap_or("").trim();
    if !explicit.is_empty() { return explicit.to_string() }
    std::env::var("DSH_SESSION_ID").unwrap_or_default().trim().to_string()
}

/// 会话 -> lead 任务绑定。写在 data/lead-sessions/<session>.tasks.json，
/// 以 project_id 为二级键；同一会话第二次调用复用，不重复建 lead 任务。
/// 返回 (task_id, 是否新建)。
pub fn bind_lead_task_id(store: &Store, project_id: &str) -> Result<(String, bool), String> {
    let session = binding_session(None);
    bind_lead_task_id_for_session(store, project_id, &session)
}

/// lead 任务绑定的唯一落盘点：MMKV（mortis leadN）与 tasks.json 必须指向同一份。
pub fn write_lead_task_binding_for_session(
    store: &Store,
    session_id: &str,
    project_id: &str,
    task_id: &str,
) -> Result<(), String> {
    let session = session_id.trim();
    if session.is_empty() || task_id.trim().is_empty() {
        return Err("session/task_id 不能为空".into());
    }
    let path = store
        .root
        .join("lead-sessions")
        .join(format!("{}.tasks.json", safe_session_file_name(session)));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut v = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if !v.is_object() {
        v = serde_json::json!({});
    }
    v[project_id] = serde_json::json!(task_id.trim());
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, v.to_string()).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

/// 显式会话版：tba_dispatch 透传的发起会话用它建/复用 lead 任务。
pub(crate) fn bind_lead_task_id_for_session(
    store: &Store,
    project_id: &str,
    session_id: &str,
) -> Result<(String, bool), String> {
    let session = session_id.trim();
    let session = if session.is_empty() { current_agent() } else { session.to_string() };
    let path = store
        .root
        .join("lead-sessions")
        .join(format!("{}.tasks.json", safe_session_file_name(&session)));
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(id) = v.get(project_id).and_then(|x| x.as_str()).filter(|s| !s.is_empty()) {
                return Ok((id.to_string(), false));
            }
        }
    }
    // 新会话/新 lead：旧会话留下的邮件水位与 session 绑定整表作废。
    clear_stale_task_state(store);
    // 新会话按需归档旧 owner 的 binding；活跃任务/仍活着的子会话不会动。
    let _ = store.prune_tag_map(&session, 7, child_session_recent);
    let agent = current_agent();
    let title = lead_title_for(&session);
    let title = if store
        .active_claims()
        .iter()
        .any(|c| c.task_name == title && c.agent != agent)
    {
        format!("{title} [{agent}]")
    } else {
        title
    };
    let result = start(store, project_id, &title, "", &agent)?;
    let task_id = result.claim.task_id.clone();
    let mut v = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if !v.is_object() {
        v = serde_json::json!({});
    }
    write_lead_task_binding_for_session(store, &session, project_id, &task_id)?;
    record_lead_session(store, &session, &result.claim, None);
    Ok((task_id, true))
}

/// 本会话的 lead 任务绑定文件路径（会话 -> project_id: task_id）。
fn lead_binding_path(store: &Store, project_id: &str) -> std::path::PathBuf {
    let session = std::env::var("DSH_SESSION_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(current_agent);
    let _ = project_id;
    store.root
        .join("lead-sessions")
        .join(format!("{}.tasks.json", safe_session_file_name(&session)))
}

/// tagged dispatch 用：bind 命中缓存 id 时先查远端，任务已不存在就清缓存重建。
/// 只做 best-effort 校验，任何失败都抛给调用方（调用方 eprintln 后继续 DISPATCH）。
pub fn bind_lead_task_id_checked(store: &Store, project_id: &str) -> Result<(String, bool), String> {
    let (task_id, created) = bind_lead_task_id(store, project_id)?;
    if created {
        return Ok((task_id, created));
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    let alive = ctx.task_info(&task_id).ok().map(|info| {
        if !info.title.contains("lead:") {
            return false;
        }
        // 历史任务可能带 lead:fin: 标记，仍算当前 lead（由 normalize 去掉标记）。
        let stages = ctx.ensure_stages(project_id).unwrap_or_default();
        let stage_name = stages
            .iter()
            .find(|s| s.id == info.stage_id)
            .map(|s| s.name.as_str())
            .unwrap_or_default();
        // 「已解决」也会被 close_done_tasks_to_closed_list 升级为「已完成」，
        // 不能当可复用 lead：交给 normalize 拉回「进行中」前先认它是有效绑定。
        stage_name != STAGE_CLOSED
    }).unwrap_or(false);
    if alive {
        return Ok((task_id, false));
    }
    // 远端查无此 id / 不是 lead / 已完成：旧绑定作废，重建一条。
    clear_lead_binding(store, project_id);
    bind_lead_task_id(store, project_id)
}

/// sub 启动专用：把绑定的 lead 任务规整到「进行中」+「进行中」列，标题去掉历史 fin: 标记。
///
/// 历史原因：v0.2.68~0.2.89 的 ask --done 会给 lead 标题插 `fin:` 并把任务转「已解决」，
/// 0.2.90 取消了标记但旧任务可能仍残留 `lead:fin:` 标题或停在被批量收尾后的终态。
/// 这里按当前会话的权威标题重命名、把状态/看板列拉回「进行中」，并同步本地台账，
/// 保证 tba sub 启动后 lead 任务停在「进行中」且标题不带 fin:。
pub fn normalize_lead_for_sub_startup(
    store: &Store,
    project_id: &str,
    lead_task_id: &str,
) -> Result<(), String> {
    let want_title = lead_title();
    let mut ctx = Ctx::new(store.clone(), false)?;

    // 1) 标题：远端去掉历史 fin: / 旧标题，统一为 lead: <session_id>。
    // 本地 claim 台账不再读写；标题权威在 Teambition，会话绑定在 lead-sessions。
    if let Ok(info) = ctx.task_info(lead_task_id) {
        if info.title != want_title {
            ctx.update_task_content(lead_task_id, &want_title, "")?;
        }
    }

    // 2) 状态 + 看板列都回到「进行中」；即使任务在「已完成」列也照常拉回。
    sync_lead_stage_by_task_id(store, project_id, lead_task_id, STAGE_DOING)?;
    Ok(())
}

/// 清掉当前会话在当前项目下的 lead 绑定缓存（不动其它项目/会话）。
fn clear_lead_binding(store: &Store, project_id: &str) {
    let path = lead_binding_path(store, project_id);
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(obj) = v.as_object_mut() {
                obj.remove(project_id);
            }
            let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
            let _ = std::fs::write(&tmp, v.to_string()).and_then(|_| std::fs::rename(&tmp, &path));
        }
    }
}

fn cached_lead_task_id(store: &Store, project_id: &str) -> Option<String> {
    let session = binding_session(None);
    lead_task_id_for_session(store, project_id, &session)
}

/// 指定会话在项目下的 lead task 绑定：ask 省略目标时只读绑定，绝不新建 task。
pub(crate) fn lead_task_id_for_session(store: &Store, project_id: &str, session: &str) -> Option<String> {
    let path = store
        .root
        .join("lead-sessions")
        .join(format!("{}.tasks.json", safe_session_file_name(session)));
    std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| v.get(project_id).and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(str::to_string))
}

/// 按当前会话绑定的 lead task id 同步工作流状态 + 看板列。
///
/// 只动传进来的 `lead_task_id`，且必须先和 lead-sessions 绑定对上；
/// 已结束的 lead（列「已完成」）也照常拉回目标状态，不新建、不碰别的任务。
pub(crate) fn sync_lead_stage_by_task_id(
    store: &Store,
    project_id: &str,
    lead_task_id: &str,
    stage_name: &str,
) -> Result<bool, String> {
    let session = binding_session(None);
    sync_lead_stage_by_task_id_for_session(store, project_id, lead_task_id, stage_name, &session)
}

/// 显式会话版：派活只拉回发起会话绑定的 lead，绝不碰 listener 自己的 lead。
pub(crate) fn sync_lead_stage_by_task_id_for_session(
    store: &Store,
    project_id: &str,
    lead_task_id: &str,
    stage_name: &str,
    session_id: &str,
) -> Result<bool, String> {
    if lead_task_id_for_session(store, project_id, session_id).as_deref() != Some(lead_task_id) {
        return Ok(false);
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    let stages = ctx.ensure_stages(project_id)?;
    let Some(stage) = ctx.find_stage(&stages, stage_name).cloned() else {
        return Err(format!("缺少「{stage_name}」阶段"));
    };
    let cur = ctx
        .task_info(lead_task_id)
        .map(|t| t.stage_id)
        .unwrap_or_default();
    ctx.move_task_if_changed(lead_task_id, &cur, &stage)?;

    let cfg = ctx.tb.cfg.clone();
    let list_name = match stage_name {
        STAGE_DOING => cfg.tasklist_claim,
        STAGE_WAIT => cfg.tasklist_wait,
        STAGE_DONE => cfg.tasklist_done,
        STAGE_CLOSED => cfg.tasklist_closed,
        _ => String::new(),
    };
    if !list_name.is_empty() {
        let _ = ctx.move_to_list(lead_task_id, project_id, &list_name);
    }

    // 本地台账按 task_id 找：已结束的 claim 也要跟着回写，不能只看 active。
    if let Some(c) = store
        .load_claims()
        .into_iter()
        .find(|c| c.task_id == lead_task_id)
    {
        store.patch_claim(&c.claim_id, |cl| {
            cl.stage_from = cl.stage_to.clone();
            cl.stage_to = stage_name.to_string();
        })?;
    }
    Ok(true)
}

/// lead_report 按绑定找 lead claim：已结束（「已解决」/「已完成」）的也复用，
/// 不靠 find_active_lead 再建一条，保证只改会话绑定的那一条。
fn lead_claim_by_binding(store: &Store, project_id: &str) -> Option<Claim> {
    let id = cached_lead_task_id(store, project_id)?;
    store
        .load_claims()
        .into_iter()
        .find(|c| c.task_id == id && c.task_name.starts_with("lead:"))
}

/// 按 session_id 找到当前会话在本项目下**可挂父**的 lead task id。
/// 已解决（STAGE_DONE）已改为进行态（unset），服务端允许挂子任务，所以这里不再因为
/// 「lead 已解决」而重建；只有绑定指向的 lead 本地已无 claim（或已彻底完成）时才重建。
/// 这样 a4 时代的「已解决就重建 lead」兜底按需简化为「缺失才重建」。
pub fn lead_task_id_for_parent(store: &Store, project_id: &str) -> Result<String, String> {
    let session = binding_session(None);
    lead_task_id_for_parent_for_session(store, project_id, &session)
}

/// 显式会话版：优先读该会话的 lead 绑定，没有才为该会话建一条。
pub(crate) fn lead_task_id_for_parent_for_session(
    store: &Store,
    project_id: &str,
    session_id: &str,
) -> Result<String, String> {
    // 绑定文件是唯一权威：claim 台账可能被清理，不再拿 claim 是否存在判断绑定是否有效。
    if let Some(id) = lead_task_id_for_session(store, project_id, session_id) {
        return Ok(id);
    }
    bind_lead_task_id_for_session(store, project_id, session_id).map(|(id, _)| id)
}

/// sub 启动第一步：当前会话在远端是否已有 lead task。
/// 只看当前会话标题和本地绑定，不按 session_id 过滤其它任务。
pub fn has_lead_task_for_session(store: &Store, project_id: &str) -> bool {
    let prefix = lead_title();
    // 历史 lead:fin: 也算当前会话的 lead，避免 sub 启动时误判成新会话、把活动任务收尾。
    let is_lead = |title: &str| title.starts_with(&prefix) || title.starts_with("lead:fin:");
    if let Some(id) = cached_lead_task_id(store, project_id) {
        if let Ok(mut ctx) = Ctx::new(store.clone(), false) {
            if let Ok(info) = ctx.task_info(&id) {
                if is_lead(&info.title) {
                    return true;
                }
            }
        }
    }
    let Ok(mut ctx) = Ctx::new(store.clone(), false) else { return false };
    let stages = ctx.ensure_stages(project_id).unwrap_or_default();
    for name in [STAGE_DOING, STAGE_WAIT, STAGE_DONE] {
        let Some(stage) = stages.iter().find(|s| s.name == name).cloned() else { continue };
        if let Ok(tasks) = ctx.list_tasks(project_id, &stage) {
            if tasks.iter().any(|t| is_lead(&t.title)) {
                return true;
            }
        }
    }
    false
}

/// sub 启动第二步：当前会话没有 lead task 时，把进行中/待回复/已解决的任务
/// 批量挪到看板列「已完成」。只改列，不改工作流状态，不按 session 过滤。
pub fn archive_active_tasks_to_closed_list(store: &Store, project_id: &str) -> Vec<String> {
    let mut ctx = match Ctx::new(store.clone(), false) {
        Ok(c) => c,
        Err(e) => return vec![format!("活动任务挪列跳过（Ctx 失败）: {e}")],
    };
    let cfg = ctx.tb.cfg.clone();
    let stages = match ctx.ensure_stages(project_id) {
        Ok(s) => s,
        Err(e) => return vec![format!("活动任务挪列跳过（阶段查询失败）: {e}")],
    };
    let target_id = ctx
        .task_lists(project_id)
        .unwrap_or_default()
        .into_iter()
        .find(|l| l.name == cfg.tasklist_closed)
        .map(|l| l.id)
        .unwrap_or_default();
    if target_id.is_empty() {
        return vec![format!("找不到看板列「{}」，跳过挪列", cfg.tasklist_closed)];
    }
    let Some(tool) = cached_move_tool(&ctx) else {
        return vec!["找不到移列工具，跳过挪列".to_string()];
    };
    let mut out = Vec::new();
    for name in [STAGE_DOING, STAGE_WAIT, STAGE_DONE] {
        let Some(stage) = stages.iter().find(|s| s.name == name).cloned() else { continue };
        let tasks = match ctx.list_tasks(project_id, &stage) {
            Ok(t) => t,
            Err(e) => {
                out.push(format!("列「{name}」任务查询失败: {e}"));
                continue;
            }
        };
        for task in tasks {
            if task.list_id == target_id {
                continue;
            }
            match move_task_to_list_cached(
                &mut ctx, &tool, &task.id, project_id, &cfg.tasklist_closed, &target_id, &task.list_id,
            ) {
                Ok(()) => out.push(format!("任务 {} 已挪到列「{}」（状态未改）", task.id, cfg.tasklist_closed)),
                Err(e) => out.push(format!("任务 {} 挪列失败: {e}", task.id)),
            }
        }
    }
    out
}
/// 给 lead 文案补的未完成计数。查询失败时不污染正文（宁可少一句，不让开工报错）。
pub fn unfinished_count_suffix(store: &Store, project_id: &str) -> String {
    match list_unfinished_tasks(store, project_id) {
        Ok(tasks) if !tasks.is_empty() => format!("剩余未完成task：{}", tasks.len()),
        _ => String::new(),
    }
}

/// 用户回 9 时调用：列出未完成 task 的 id + title，逐条改成「进行中」+「进行中」列。
/// 返回可直接塞给 lead 的短文案（含计数）；查询失败返回可诊断的错误。
pub fn aggregate_unfinished_for_lead(store: &Store, project_id: &str) -> Result<String, String> {
    let tasks = list_unfinished_tasks(store, project_id)
        .map_err(|e| format!("聚合未完成任务失败: {e}"))?;
    let n = tasks.len();
    let mut out = format!("剩余未完成task：{n}\n");
    if n == 0 {
        return Ok(out);
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    let stages = ctx.ensure_stages(project_id)?;
    let doing = ctx
        .find_stage(&stages, STAGE_DOING)
        .ok_or("缺少「进行中」阶段")?
        .clone();
    let cfg = ctx.tb.cfg.clone();
    let target_id = ctx
        .task_lists(project_id)
        .unwrap_or_default()
        .into_iter()
        .find(|l| l.name == cfg.tasklist_claim)
        .map(|l| l.id)
        .unwrap_or_default();
    let tool = cached_move_tool(&ctx);
    let mut warnings = Vec::new();
    for t in &tasks {
        out.push_str(&format!("- {}  {}\n", t.id, t.title));
        let info = match ctx.task_info(&t.id) {
            Ok(i) => i,
            Err(e) => {
                warnings.push(format!("任务 {} 读详情失败: {e}", t.id));
                continue;
            }
        };
        if let Err(e) = ctx.move_task_if_changed(&t.id, &info.stage_id, &doing) {
            warnings.push(format!("任务 {} 改成「进行中」失败: {e}", t.id));
            continue;
        }
        if target_id.is_empty() {
            warnings.push(format!("找不到看板列「{}」，任务 {} 只改了状态", cfg.tasklist_claim, t.id));
        } else if let Some(tool) = &tool {
            if let Err(e) = move_task_to_list_cached(
                &mut ctx, tool, &t.id, project_id, &cfg.tasklist_claim, &target_id, &info.list_id,
            ) {
                warnings.push(format!("任务 {} 移列「{}」失败: {e}", t.id, cfg.tasklist_claim));
            }
        } else {
            warnings.push(format!("找不到移列工具，任务 {} 只改了状态", t.id));
        }
    }
    for w in warnings {
        out.push_str(&format!("⚠ {w}\n"));
    }
    Ok(out)
}

// 从 URL / 裸 id 里抠出任务 id。
// 支持 https://www.teambition.com/task/<id>、带查询串、带尾斜杠、裸 id。
pub fn parse_task_ref(s: &str) -> String {
    let t = s.trim().trim_end_matches('/');
    if let Some(i) = t.rfind("/task/") {
        let rest = &t[i + 6..];
        // 真实任务 id 是 24 位十六进制；允许 - 和 _ 是为了兼容 mock / 自定义 id。
        let id: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !id.is_empty() {
            return id;
        }
    }
    t.to_string()
}

// 评论正文。真实 Teambition 的 content 是 JSON 字符串
// {"comment":"...","renderMode":"markdown"}，要再解一层。
fn comment_text(v: &serde_json::Value) -> String {
    if let Some(s) = v.get("content").and_then(|c| c.as_str()) {
        if let Ok(j) = serde_json::from_str::<serde_json::Value>(s) {
            if let Some(t) = get_str(&j, &["comment", "content", "text"]) {
                return t;
            }
        }
        return s.to_string();
    }
    if let Some(c) = v.get("content") {
        if let Some(t) = get_str(c, &["comment", "content", "text"]) {
            return t;
        }
    }
    get_str(v, &["message", "text", "comment"]).unwrap_or_default()
}

// 比较两个 ISO 时间戳，a 是否晚于 b。解析不了就当不晚（宁可漏读也不误判）。
pub fn ts_after(a: &str, b: &str) -> bool {
    fn epoch(s: &str) -> Option<i64> {
        chrono::DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|t| t.timestamp())
    }
    match (epoch(a), epoch(b)) {
        (Some(x), Some(y)) => x > y,
        _ => false,
    }
}

/// claim 台账已退役：只造一个进程内临时 Claim，给仍按 Claim 取字段的下游用。
/// 不读写 claims.jsonl；权威来源是 Teambition 任务 + tag-map + task-state。
fn transient_claim(
    task_id: &str,
    task_name: &str,
    project_id: &str,
    stage_to: &str,
    agent: &str,
    tasklist_from: &str,
) -> Claim {
    Claim {
        claim_id: task_id.to_string(),
        task_id: task_id.to_string(),
        task_name: task_name.to_string(),
        project_id: project_id.to_string(),
        stage_from: stage_to.to_string(),
        stage_to: stage_to.to_string(),
        agent: agent.to_string(),
        cwd: std::env::current_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        created_at: chrono::Local::now().to_rfc3339(),
        updated_at: chrono::Local::now().to_rfc3339(),
        note: String::new(),
        last_note: String::new(),
        heartbeat_at: String::new(),
        tasklist_from: tasklist_from.to_string(),
        question: String::new(),
    }
}

/// ask 路径的 claim-free 任务快照：权威来自 Teambition 任务 + tag-map + 项目绑定。
/// 不读 claims.jsonl；取不到远端详情时按进行中处理，保证提问流程不被空台账卡死。
fn ask_claim_snapshot(store: &Store, task_id: &str) -> Result<Claim, String> {
    let binding = store
        .load_tag_map()
        .into_iter()
        .find(|(_, b)| b.task_id == task_id);
    let project_id = binding
        .as_ref()
        .map(|(_, b)| b.project_id.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| load_marker_task(store, task_id))
        .or_else(|| read_project_binding())
        .unwrap_or_default();
    let mut ctx = Ctx::new(store.clone(), false)?;
    let mut title = String::new();
    let mut list_id = String::new();
    let mut stage_to = STAGE_DOING.to_string();
    if let Ok(info) = ctx.task_info(task_id) {
        title = info.title;
        list_id = info.list_id;
        if let Ok(stages) = ctx.ensure_stages(&project_id) {
            if let Some(s) = stages.into_iter().find(|s| s.id == info.stage_id) {
                stage_to = s.name;
            }
        }
    }
    // 远端没给标题时，从 claim-free 本地来源补：会话 lead 绑定 / tag-map + brief 文件头。
    if title.is_empty() {
        if cached_lead_task_id(store, &project_id).as_deref() == Some(task_id) {
            title = lead_title();
        } else if let Ok(s) = std::fs::read_to_string(brief_path(task_id)) {
            title = s
                .lines()
                .find(|l| l.starts_with("## 子任务："))
                .map(|l| l.trim_start_matches("## 子任务：").trim().to_string())
                .unwrap_or_default();
        }
    }
    let agent = binding.map(|(tag, _)| tag).unwrap_or_default();
    Ok(transient_claim(task_id, &title, &project_id, &stage_to, &agent, &list_id))
}

pub struct TakeResult {
    pub claim: Claim,
    pub warnings: Vec<String>,
    // 该任务本来就被占着（幂等返回原 claim）
    pub existed: bool,
    // 动作做完后**回读**到的真实看板列名（不是配置里的期望值）。
    // 用来证明「真的挪过去了」，而不是「我们以为挪过去了」。
    pub list_now: String,
}

// 接单：URL / 任务 id -> 进行中 + 列2，写台账。
pub fn take(store: &Store, target: &str, agent: &str) -> Result<TakeResult, String> {
    let task_id = parse_task_ref(target);
    if task_id.is_empty() {
        return Err("没解析出任务 id。用法: tba take https://www.teambition.com/task/<id>".into());
    }
    // 先回收死会话，避免任务被一个已经不存在的会话占着。
    let _ = sweep(store, false);

    let mut ctx = Ctx::new(store.clone(), false)?;
    let project_id = ctx.task_project_id(&task_id)?;
    let stages = ctx.ensure_stages(&project_id)?;
    let doing = ctx
        .find_stage(&stages, STAGE_DOING)
        .ok_or("缺少「进行中」阶段")?
        .clone();
    let detail = ctx.task_info(&task_id)?;
    // 记下接单前它原本在哪个阶段（多半是「未完成」，也可能是别的）。
    let from_stage = stages
        .iter()
        .find(|s| s.id == detail.stage_id)
        .map(|s| s.name.clone())
        .unwrap_or_else(|| STAGE_TODO.to_string());

    // 已完成/已关闭的任务不该被领。
    if let Some(s) = stages.iter().find(|s| s.id == detail.stage_id) {
        if s.name == STAGE_DONE || s.name == STAGE_CLOSED {
            return Err(format!(
                "任务「{}」当前是「{}」，已完成/已关闭，不能领取。要重做请先在 Teambition 里把它改回「未完成」。",
                detail.title, s.name
            ));
        }
    }

    // 幂等：同一任务已有活动 claim（running 或 waiting），直接返回。
    // 例外：任务已经被拖回队列列（列1）——那是用户明确要求重接，旧 claim 作废。
    if let Some(c) = store.find_active_claim(&task_id) {
        let list_now = ctx.task_list_name(&project_id, &task_id);
        let in_queue = !list_now.is_empty() && list_now == ctx.tb.cfg.tasklist_queue;
        if !in_queue {
            return Ok(TakeResult {
                claim: c,
                warnings: vec![],
                existed: true,
                list_now,
            });
        }
        let _ = store.set_claim_stage(&c.claim_id, STAGE_TODO, "任务被拖回列1，用户要求重接");
    }

    let cfg = ctx.tb.cfg.clone();
    let cur_list_id = ctx.task_list_id(&project_id, &task_id);
    let from_list = ctx.list_name_of(&project_id, &cur_list_id);
    let claim = Claim {
        claim_id: task_id.clone(),
        task_id: task_id.clone(),
        task_name: detail.title.clone(),
        project_id: project_id.clone(),
        stage_from: from_stage,
        stage_to: STAGE_DOING.to_string(),
        agent: agent.to_string(),
        cwd: std::env::current_dir()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        created_at: chrono::Local::now().to_rfc3339(),
        updated_at: chrono::Local::now().to_rfc3339(),
        note: String::new(),
        last_note: String::new(),
        heartbeat_at: String::new(),
        tasklist_from: from_list,
        question: String::new(),
    };
    // 先记账，再动线上。移动失败则标记 failed，不留下「以为领了其实没领」的假象。
    store.append_claim(&claim)?;
    if let Err(e) = ctx.move_task_if_changed(&task_id, &detail.stage_id, &doing) {
        let _ = store.set_claim_stage(&claim.claim_id, STAGE_TODO, &e);
        return Err(format!("已记账但把任务改成「进行中」失败: {e}"));
    }
    let mut warnings = Vec::new();
    if !ctx
        .move_to_list(&task_id, &project_id, &cfg.tasklist_claim)
        .unwrap_or(false)
    {
        warnings.push(format!(
            "没能把任务挪到看板列「{}」（列名不存在或接口拒绝）。状态已改为「进行中」，列需要你在网页手动拖。",
            cfg.tasklist_claim
        ));
    }
    // 回读真实列，别拿配置当结果。
    let list_now = ctx.task_list_name(&project_id, &task_id);
    Ok(TakeResult {
        claim,
        warnings,
        existed: false,
        list_now,
    })
}

// 开工：没有现成任务时，直接新建一条并立刻进入「进行中 + 列2」。
//
// 和 take 的区别：take 是接用户已经建好的任务（给链接/id），
// start 是用户只在文案里写了「要做什么」，由 agent 自己把任务建出来。
//
// 建任务必须两步：task.create 只能建在 kind=start 的「未完成」里，
// 建完再挪到「进行中」。所以 claim.stage_from 记「未完成」——
// 会话断开时回滚到「未完成 + 列1」，正好回到队列里等下一个 agent。
pub fn start(
    store: &Store,
    project_id: &str,
    title: &str,
    note: &str,
    agent: &str,
) -> Result<TakeResult, String> {
    start_with_parent(store, project_id, title, note, agent, "", false)
}

/// 本地记下 parentTaskId：远端挂父失败（父已终态）时，lead 回 1 仍按父子关系收尾。
fn record_local_parent(store: &Store, task_id: &str, parent_task_id: &str) {
    if parent_task_id.trim().is_empty() {
        return;
    }
    if let Err(e) = store.update_task_state(task_id, |s| s.parent = parent_task_id.to_string()) {
        eprintln!("⚠ 记不下本地 parentTaskId 映射（收尾联动可能漏掉）: {e}");
    }
}

/// 同 start，但新建任务时带 parentTaskId；服务端拒绝时回退成独立任务并告警。
pub fn start_with_parent(
    store: &Store,
    project_id: &str,
    title: &str,
    note: &str,
    agent: &str,
    parent_task_id: &str,
    claim_free: bool,
) -> Result<TakeResult, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("任务标题不能为空。用法: tba start --project <id> --title \"要做什么\"".into());
    }
    // 派活路径（claim_free）不再 sweep 回收本地 claim；take/lead 仍保留旧台账行为。
    if !claim_free {
        let _ = sweep(store, false);
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    let stages = ctx.ensure_stages(project_id)?;
    let todo = ctx
        .find_stage(&stages, STAGE_TODO)
        .ok_or("缺少「未完成」阶段")?
        .clone();
    let doing = ctx
        .find_stage(&stages, STAGE_DOING)
        .ok_or("缺少「进行中」阶段")?
        .clone();

    if !claim_free {
        // 旧路径：同名任务已有活动 claim 就复用。
        if let Some(c) = store
            .active_claims()
            .into_iter()
            .find(|c| c.project_id == project_id && c.task_name == title)
        {
            let list_now = ctx.task_list_name(project_id, &c.task_id);
            return Ok(TakeResult { claim: c, warnings: vec![], existed: true, list_now });
        }
    } else {
        // 派活路径：按 Teambition「进行中」阶段里同名任务去重，不读 claim。
        if let Ok(tasks) = ctx.list_tasks(project_id, &doing) {
            if let Some(t) = tasks.into_iter().find(|t| t.title == title) {
                let list_now = ctx.task_list_name(project_id, &t.id);
                return Ok(TakeResult {
                    claim: transient_claim(&t.id, &t.title, project_id, STAGE_DOING, agent, &t.list_id),
                    warnings: vec![],
                    existed: true,
                    list_now,
                });
            }
        }
    }

    let cfg = ctx.tb.cfg.clone();
    let task_id = if parent_task_id.is_empty() {
        ctx.create_task(project_id, &todo, title, note, "")?
    } else {
        match ctx.create_task_with_parent(project_id, &todo, title, note, "", parent_task_id) {
            Ok(id) => {
                record_local_parent(store, &id, parent_task_id);
                id
            }
            Err(e) => {
                // 远端拒绝（典型：父任务已完成/end 态，服务端不允许 ancestor done）：
                // 仍把任务建出来，但本地记下 parentTaskId，lead 回 1 照样能联动收尾。
                eprintln!("⚠ parentTaskId={parent_task_id} 被服务端拒绝（{e}）；回退建独立任务，本地记下父关系");
                let id = ctx.create_task(project_id, &todo, title, note, "")?;
                record_local_parent(store, &id, parent_task_id);
                id
            }
        }
    };
    // 新建的任务落在哪个列由服务端决定（默认列1），这里如实读回来。
    let from_list = ctx.task_list_name(project_id, &task_id);

    let claim = if claim_free {
        // 临时 Claim 只在本次调用链里传字段，不落本地台账。
        transient_claim(&task_id, title, project_id, STAGE_DOING, agent, &from_list)
    } else {
        let c = Claim {
            claim_id: task_id.clone(),
            task_id: task_id.clone(),
            task_name: title.to_string(),
            project_id: project_id.to_string(),
            stage_from: STAGE_TODO.to_string(),
            stage_to: STAGE_DOING.to_string(),
            agent: agent.to_string(),
            cwd: std::env::current_dir()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
            created_at: chrono::Local::now().to_rfc3339(),
            updated_at: chrono::Local::now().to_rfc3339(),
            note: "由 tba start 新建".to_string(),
            last_note: String::new(),
            heartbeat_at: String::new(),
            tasklist_from: from_list,
            question: String::new(),
        };
        store.append_claim(&c)?;
        c
    };
    if let Err(e) = ctx.move_task_if_changed(&task_id, &todo.id, &doing) {
        if !claim_free {
            let _ = store.set_claim_stage(&claim.claim_id, STAGE_TODO, &e);
        }
        return Err(format!("任务已创建（{task_id}）但改成「进行中」失败: {e}"));
    }
    let mut warnings = Vec::new();
    if !ctx
        .move_to_list(&task_id, project_id, &cfg.tasklist_claim)
        .unwrap_or(false)
    {
        warnings.push(format!(
            "任务已建好并设为「进行中」，但没能挪到看板列「{}」（列名不存在或接口拒绝），列需要手动拖。",
            cfg.tasklist_claim
        ));
    }
    Ok(TakeResult {
        claim,
        warnings,
        existed: false,
        list_now: ctx.task_list_name(project_id, &task_id),
    })
}

// 「添加一个任务」指令：从用户原话里拆出项目名（可选）和任务标题。
// 支持 "添加一个任务：xxx" / "添加任务 xxx" / "给xx项目添加一个任务：xxx"。
#[derive(Debug, Clone, PartialEq)]
pub struct AddTaskRequest {
    pub project: Option<String>,
    pub title: String,
}

pub fn parse_add_task(text: &str) -> Option<AddTaskRequest> {
    let s = text.trim();
    let (pos, marker_len) = s
        .find("添加一个任务")
        .map(|i| (i, "添加一个任务".len()))
        .or_else(|| s.find("添加任务").map(|i| (i, "添加任务".len())))?;
    let before = s[..pos].trim();
    let rest = &s[pos + marker_len..];
    let trimmed = rest.trim_start();
    let title = if let Some(t) = trimmed
        .strip_prefix('：')
        .or_else(|| trimmed.strip_prefix(':'))
        .or_else(|| trimmed.strip_prefix('，'))
        .or_else(|| trimmed.strip_prefix(','))
    {
        t.trim()
    } else if trimmed.len() != rest.len() {
        trimmed
    } else {
        return None;
    };
    if title.is_empty() {
        return None;
    }
    // "给xx项目添加一个任务" -> 项目名 xx项目；精确匹配时允许带「项目」后缀。
    let project = before.rfind('给').and_then(|i| {
        let p = before[i + '给'.len_utf8()..]
            .trim()
            .trim_end_matches(|c: char| c == '，' || c == ',' || c == '。')
            .trim();
        if p.is_empty() {
            None
        } else {
            Some(p.to_string())
        }
    });
    Some(AddTaskRequest {
        project,
        title: title.to_string(),
    })
}

// 用户说的项目名 -> 项目 id。先精确，再试去掉「项目」后缀，最后才做唯一包含匹配。
// 多义时不猜，交回调用方走 ask 确认。
pub fn match_project_id(projects: &[(String, String)], name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some((id, _)) = projects.iter().find(|(_, n)| n == name) {
        return Some(id.clone());
    }
    let bare = name.strip_suffix("项目").unwrap_or(name).trim();
    if !bare.is_empty() {
        if let Some((id, _)) = projects.iter().find(|(_, n)| n == bare) {
            return Some(id.clone());
        }
    }
    let needle = name.to_lowercase();
    let mut hits = projects
        .iter()
        .filter(|(_, n)| n.to_lowercase().contains(&needle))
        .map(|(id, _)| id.clone());
    let first = hits.next()?;
    if hits.next().is_none() {
        Some(first)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AddTaskResult {
    pub task_id: String,
    pub list_warning: Option<String>,
}

// 纯建任务：落在「未完成」+ 看板列「未完成」，不 claim、不挪到其他状态。
// 和 start 的区别正是这里——start 会建 claim、推到「进行中」。
pub fn add_todo_task(
    store: &Store,
    project_id: &str,
    title: &str,
    note: &str,
) -> Result<AddTaskResult, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("任务标题不能为空".into());
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    let stages = ctx.ensure_stages(project_id)?;
    let todo = ctx
        .find_stage(&stages, STAGE_TODO)
        .ok_or("缺少「未完成」阶段")?
        .clone();
    let task_id = ctx.create_task(project_id, &todo, title, note, "")?;
    let queue = ctx.tb.cfg.tasklist_queue.clone();
    let list_warning = if ctx
        .move_to_list(&task_id, project_id, &queue)
        .unwrap_or(false)
    {
        None
    } else {
        Some(format!("任务已创建（{task_id}）但没能挪到看板列「{queue}」，需手动拖到「未完成」列。"))
    };
    Ok(AddTaskResult {
        task_id,
        list_warning,
    })
}

// 「做完了，请确认」的标准问题。`ask --done` 用它，免得 agent 每次自己编数字选项、
// 编漏一个（最常见是忘了 1 收尾）。
pub const DONE_QUESTION: &str = "已解决，请确认：\n\n\
1 = 确认交付，升级为「已完成」（转列「已完成」）\n\
2 = 先写项目记忆（回「进行中」，写完再问一次）\n\
3+ = 有问题，继续改（agent 给选项时从 3 起编号；1/2 是系统保留号）\n\n\
直接回复数字即可。会话会一直挂着等你，不会自己结束。";

// 自定义问题里 1/2 是系统保留号：用户回 1 会被 tb 直接收尾、回 2 会被当成写记忆，
// agent 写在问题里的选项语义根本到不了 agent 手上。发信前拦下来，别靠文案自觉。
// 只认明确的编号行（1 = / 1＝ / 1. / 1、 / 1) / 1： ），
// 正文里的「1 个窗口」「2026 年」不算，别误拒正常问题。
pub fn validate_custom_question(q: &str) -> Result<(), String> {
    for line in q.lines() {
        let t = line.trim_start();
        let rest = match t.as_bytes().first() {
            Some(b'1') | Some(b'2') => &t[1..],
            _ => continue,
        };
        let sep = rest.trim_start().chars().next();
        if sep.map_or(false, |c| "=＝.、)）:：".contains(c)) {
            return Err(format!(
                "问题里用了系统保留号当选项编号：{t}\n\
                 1 = 已完成收尾、2 = 先写项目记忆，这两个数字由 tb 直接执行，agent 不能占用。\n\
                 自定义选项请从 3 起编号（3/4/5…），重跑 `tba ask <task_id> -q \"...\"`。"
            ));
        }
    }
    Ok(())
}

// 手机端 Teambition 不渲染内置备注 `note`，任务详情里的备注是一片空白。
// 所以把「本轮待回复内容」再镜像一份到文本自定义字段「待回复」。
// 字段要在项目里先建好、并绑到任务类型(sfc)，否则任务详情根本不显示它。
pub const REPLY_CF_NAME: &str = "待回复";

// text 字段的值格式是 [{"title":"..."}]，[] 表示清空。
// 纯函数，单测可覆盖：漏一个括号手机上就是一片空白，值得钉死。
fn reply_field_json(text: &str) -> String {
    if text.trim().is_empty() {
        "[]".to_string()
    } else {
        json!([{ "title": text }]).to_string()
    }
}

// 写入 / 清空「待回复」字段。按字段名定位（cfName），不用先查字段 ID。
// 字段不存在、工具没识别到、网关报错都只警告：邮件和任务备注是主通道，
// 字段只是手机端的镜像，绝不能因为它失败就卡住 ask / resume。
fn sync_reply_field(ctx: &mut Ctx, claim: &Claim, text: &str) {
    let tool = match ctx.need("update_customfield", &ctx.map.update_customfield) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("⚠ 没同步「{REPLY_CF_NAME}」字段: {e}");
            return;
        }
    };
    let args = json!({
        "taskId": claim.task_id,
        "cfName": REPLY_CF_NAME,
        "jsonValue": reply_field_json(text),
    });
    if let Err(e) = ctx.tb.call(&tool, args) {
        eprintln!("⚠ 没同步「{REPLY_CF_NAME}」字段（不影响回复）: {e}");
    }
}

// 提问：进行中 -> 待回复（列3），把问题写进任务备注等用户评论回复。
// 保留发邮件（真正提问路径）；静默场景直接调 ask_with_report(..., false)。
pub fn ask(store: &Store, claim_id: &str, question: &str) -> Result<Claim, String> {
    ask_with_report(store, claim_id, question, None, None, true)
}

// 同 ask，但把交付报告正文一起写进任务备注；网页按任务 id 读回。
// usage_line 由 bridge 从子会话投影缓存算出的本轮用量，附在备注最后一行。
// send_mail=false：改状态/写备注/同步「待回复」字段照常，只跳过邮件与邮件水位。
pub fn ask_with_report(
    store: &Store,
    claim_id: &str,
    question: &str,
    report: Option<&str>,
    usage_line: Option<&str>,
    send_mail: bool,
) -> Result<Claim, String> {
    let mut claim = ask_claim_snapshot(store, claim_id)?;
    // 会话绑定的 lead 任务即使在「已完成」列，也要能按新命令拉回提问态。
    // 只放宽这一条；别的已收尾任务仍按原规则拒绝，避免误改其它任务。
    let bound_lead = cached_lead_task_id(store, &claim.project_id).as_deref() == Some(claim.task_id.as_str())
        && claim.task_name.starts_with("lead:");
    if !claim.active() && !bound_lead {
        return Err(format!(
            "任务当前阶段是 {}，不能提问（任务已经收尾或已被回收）",
            claim.stage_to
        ));
    }
    let q = question.trim();
    if q.is_empty() {
        return Err("问题不能为空。用法: tba ask <task_id> -q \"要问用户的话\"".into());
    }
    // 标准 --done 问题里本来就有 1 = / 2 =，那是系统动作号，不是自定义选项。
    // 其余自定义问题一律先过编号校验，别让 agent 把 1/2 占用成自己的选项。
    if q != DONE_QUESTION {
        validate_custom_question(q)?;
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    let stages = ctx.ensure_stages(&claim.project_id)?;
    let is_done = q == DONE_QUESTION;
    let target_stage = if is_done { STAGE_DONE } else { STAGE_WAIT };
    let stage = ctx
        .find_stage(&stages, target_stage)
        .ok_or(format!("缺少「{target_stage}」阶段"))?
        .clone();

    // 未完成计数只算一次：邮件、「待回复」字段共用同一份文案。
    let unfin_suffix = unfinished_count_suffix(store, &claim.project_id);
    // 子代理报告整段覆盖 note（报告正文 + 本轮用量行）；
    // lead 任务的备注由 bridge 统一维护（最后一行是用量），tba 只发邮件/同步字段。
    let report_text = report.map(str::trim).filter(|s| !s.is_empty());
    if let Some(r) = report_text {
        if !claim.task_name.starts_with("lead:") {
            let note = lead_usage_note_body(r, usage_line.unwrap_or(""));
            ctx.write_task_note(&claim.task_id, &note)?;
        }
        // 子代理交回报告 = 这条活干完了，本地 brief 留着没用还占磁盘，顺手清掉。
        remove_local_brief(&claim.task_id);
    }
    // 邮件正文/待回复字段复用 last_note：传了报告就发报告，不再带上一次 note 的全文。
    // lead 任务的 last_note 由 bridge 统一维护，绝不写汇报正文；只把正文
    // 交给下面的「待回复」字段镜像。普通子任务照旧写 last_note 留报告。
    let is_lead_claim = claim.task_name.starts_with("lead:");
    if let Some(r) = report_text {
        if !is_lead_claim {
            claim.last_note = r.to_string();
        }
    }
    // claimless 回 1 可能在本地 claim 已被清理后到达；先落 marker -> task/project 映射。
    save_marker_task(store, &claim.task_id, &claim.project_id);

    // 时间戳基准：wait 用它过滤「提问之后的评论」。
    // 以前取评论的 createTime，现在 agent 不写评论了，直接取本地时间。
    let asked_at = chrono::Local::now().to_rfc3339();

    // 落盘本会话 id + 提问人：唤醒桥用 session 精确投递，askBy 防止子代理失败回灌 lead。
    // 统一写 data/task-state.json 的 task_id 条目，与邮件水位同文件。
    let session_id = std::env::var("DSH_SESSION_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    let ask_by = ask_by_for(store, &claim, &session_id);
    if !session_id.is_empty() || !ask_by.is_empty() {
        if let Err(e) = store.update_task_state(&claim.task_id, |s| {
            if !session_id.is_empty() { s.session = session_id.clone(); }
            s.ask_by = ask_by.clone();
        }) {
            eprintln!("⚠ 记不下会话绑定/提问人（唤醒可能落到旧会话）: {e}");
        }
    }
    // aN 映射是 claim-free 的；子代理自己的 session_id 只有它 ask 时才拿得到，顺手回填。
    fill_child_session_if_any(store, &claim.task_id);

    let cur = ctx
        .task_info(&claim.task_id)
        .map(|t| t.stage_id)
        .unwrap_or_default();
    ctx.move_task_if_changed(&claim.task_id, &cur, &stage)?;
    let target_list = if is_done {
        &ctx.tb.cfg.tasklist_done
    } else {
        &ctx.tb.cfg.tasklist_wait
    };
    let _ = ctx.move_to_list(&claim.task_id, &claim.project_id, &target_list.clone());

    // 阶段/问题只留在本次调用链与 Teambition 远端；不再写本地 claim 台账。
    claim.stage_from = STAGE_DOING.to_string();
    claim.stage_to = target_stage.to_string();
    claim.question = q.to_string();
    // ask_at 按 task_id 落到 TaskState，与邮件水位/会话绑定同一份文件原子写。
    store.set_ask_at(&claim.task_id, &asked_at)?;
    // 提问水位：回信一定是 UID 更大的**新**邮件。在发信之前把当时的 UIDNEXT
    // 记到 data/mail/<claim>.uid，常驻监听就只抓「这次提问之后新到的未读信」，
    // 信箱里堆积的几十封历史未读广告一封都不用下载。
    // 落盘而不是放内存：监听收到回复会退出、会话唤起后重挂，水位要能续上；
    // 手动重跑 tba wait 也仍然沿用同一次提问的水位。
    // 只有真正提问（send_mail=true）才动邮件水位、发信；--done / lead report 静默。
    if send_mail {
        if crate::mail::can_receive(&ctx.tb.cfg) {
            match crate::mail::uid_watermark(&ctx.tb.cfg) {
                Ok(wm) if wm.uidnext > 0 => {
                    crate::mail::save_watermark(&store.root, &claim.task_id, &wm);
                }
                Ok(_) => eprintln!("⚠ IMAP 没给 UIDNEXT，退回全量扫未读（不影响等回复）"),
                Err(e) => eprintln!("⚠ 读 IMAP 水位失败（退回全量扫未读，不影响等回复）: {e}"),
            }
        }
        // 邮件通知放在台账更新之后：即使发信挂了，任务状态也已经切换。
        // 失败只打 stderr：note 只放简报/报告，写失败提示会把正文冲掉。
        if let Err(e) = notify_by_mail(store, &ctx.tb.cfg, &claim, q, &claim.last_note, &unfin_suffix) {
            eprintln!("⚠ 邮件没发出去（问题已写进「待回复」字段，不影响回数字）: {e}");
        }
        // 除固定邮箱外，同一问题按已 print 的 mortis 会话逐条投递。
        // 走与邮件回传相同的 /tba-bridge/wake（payload 带 taskId/role），
        // 用户在该会话里的回复照旧由 mortis-memory -> tba 回灌。
        notify_printed_sessions(store, &claim, q);
    }
    if claim.task_name.starts_with("lead:") {
        if let Ok(sid) = std::env::var("DSH_SESSION_ID") {
            record_lead_session(store, sid.trim(), &claim, Some(asked_at.clone()));
        }
    }
    // 手机端看不到 note，把同一份邮件正文镜像到「待回复」字段。
    // lead 用本次 report 正文（不落 last_note）；其它任务沿用已写入的 last_note。
    let reply_work = if is_lead_claim { report_text.unwrap_or(&claim.last_note) } else { &claim.last_note };
    sync_reply_field(&mut ctx, &claim, &mail_body(store, &claim, q, reply_work, &unfin_suffix));

    // ask / lead ask 都按会话绑定的 lead task id 联动：普通提问进「待回复」，
    // --done 收尾提问进「已解决」。只动那一条，不顺带改别的任务。
    if let Some(lead_id) = cached_lead_task_id(store, &claim.project_id) {
        let lead_stage = if is_done { STAGE_DONE } else { STAGE_WAIT };
        if let Err(e) = sync_lead_stage_by_task_id(store, &claim.project_id, &lead_id, lead_stage) {
            eprintln!("⚠ lead 任务状态/看板列联动失败（{lead_id}）: {e}");
        }
    }
    // 不再回读 claim 台账：返回本次已更新的临时快照。
    Ok(claim)
}

// 把一段文字覆盖写入**任务备注**（Teambition 的 note 字段）。
//
// 为什么单独做命令：会话记录、思考链这类东西必须跟着任务走，
// 不能只留在 agent 的聊天窗口里（换个会话就没了）。
//
// **agent 只写备注，不写评论。** 评论是用户的输入通道：
//   - 用户手动评论 = 用户的话（wait 读这里）
//   - agent 写备注 = agent 的话（网页第一屏可见）
// 两边各占一个通道，不用再靠内容格式去猜某条是谁发的。
pub fn append_note(store: &Store, claim_id: &str, text: &str) -> Result<String, String> {
    let claim = store
        .get_claim(claim_id)
        .ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))?;
    let text = text.trim();
    if text.is_empty() {
        return Err("要写进备注的内容是空的（用 --text 或 --file 给内容）".into());
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    ctx.write_task_note(&claim.task_id, text)?;
    // 本地留一份本次正文。ask 发邮件时只用这一段，不带累积的整条任务备注。
    store.patch_claim(claim_id, |c| c.last_note = text.to_string())?;
    Ok("已写入任务备注".to_string())
}


fn safe_session_file_name(session_id: &str) -> String {
    let mut out = String::new();
    for ch in session_id.trim().chars() {
        out.push(if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.' { ch } else { '_' });
    }
    out
}

fn lead_session_map_path(root: &std::path::Path, session_id: &str) -> std::path::PathBuf {
    root.join("lead-sessions").join(format!("{}.json", safe_session_file_name(session_id)))
}

fn record_lead_session(store: &Store, session_id: &str, claim: &Claim, last_ask_at: Option<String>) {
    if session_id.trim().is_empty() { return }
    let path = lead_session_map_path(&store.root, session_id);
    if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
    let mut value = serde_json::json!({
        "claim_id": claim.claim_id,
        "task_id": claim.task_id,
        "project_id": claim.project_id,
        "agent": claim.agent,
        "cwd": claim.cwd,
        "updated_at": chrono::Local::now().to_rfc3339(),
    });
    if let Some(ts) = last_ask_at { value["last_ask_at"] = serde_json::json!(ts) }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, value.to_string()).is_ok() { let _ = std::fs::rename(tmp, path); }
}

// lead task 备注由 bridge 统一维护：每轮整段覆盖为本轮会话内容 + 用量行，不保留旧正文。
fn lead_usage_note_body(content: &str, usage_line: &str) -> String {
    let mut out = content.trim().to_string();
    let line = usage_line.trim();
    if line.is_empty() { return out }
    if !out.is_empty() { out.push('\n'); }
    out.push_str(line);
    out
}

// bridge 每轮 lead 对话结束整段覆盖备注：按会话绑定找 lead claim，
// 内容为本轮 user + lead 回复，最后一行是用量。只认活动的 lead 任务；子代理任务不碰。
fn lead_unbind_cleanup_path() -> std::path::PathBuf {
    crate::config::data_dir().join("lead-unbind-cleanups.json")
}

/// unbind 后通过 tba 落本地清理记录：DSH 断连也能在下次 bridge 刷新时清掉旧 leadN 标签。
fn record_lead_unbind_cleanup(session_id: &str, lead_n: u32) -> Result<(), String> {
    let session_id = session_id.trim();
    if session_id.is_empty() { return Ok(()) }
    let path = lead_unbind_cleanup_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut rows: Vec<serde_json::Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    rows.retain(|row| {
        row.get("session_id").and_then(serde_json::Value::as_str) != Some(session_id)
            || row.get("lead_n").and_then(serde_json::Value::as_u64) != Some(lead_n as u64)
    });
    rows.push(serde_json::json!({
        "session_id": session_id,
        "lead_n": lead_n,
        "at": chrono::Local::now().to_rfc3339(),
    }));
    if rows.len() > 200 { rows.drain(0..rows.len() - 200); }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    if std::fs::write(&tmp, serde_json::Value::Array(rows).to_string()).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
    Ok(())
}

pub fn lead_usage(store: &Store, session_id: &str, content: &str, usage_line: &str) -> Result<bool, String> {
    if let Some(n) = usage_line.trim().strip_prefix("lead-unbind:") {
        if let Ok(n) = n.parse::<u32>() {
            record_lead_unbind_cleanup(session_id, n)?;
            return Ok(true);
        }
    }
    let note = lead_usage_note_body(content, usage_line);
    if note.is_empty() { return Ok(false) }
    let raw = match std::fs::read_to_string(lead_session_map_path(&store.root, session_id)) {
        Ok(s) => s,
        Err(_) => return Ok(false),
    };
    let map: serde_json::Value = match serde_json::from_str(&raw) { Ok(v) => v, Err(_) => return Ok(false) };
    let claim_id = map.get("claim_id").and_then(|v| v.as_str()).unwrap_or("");
    if claim_id.is_empty() { return Ok(false) }
    let claim = match store.get_claim(claim_id) { Some(c) => c, None => return Ok(false) };
    if claim.stage_to == STAGE_CLOSED || !claim.task_name.starts_with("lead:") { return Ok(false) }
    let mut ctx = Ctx::new(store.clone(), false)?;
    ctx.update_task_content(&claim.task_id, "", &note)?;
    Ok(true)
}

pub fn lead_mirror(store: &Store, session_id: &str, text: &str) -> Result<bool, String> {
    let text = text.trim();
    if text.is_empty() { return Ok(false) }
    let raw = match std::fs::read_to_string(lead_session_map_path(&store.root, session_id)) {
        Ok(s) => s,
        Err(_) => return Ok(false),
    };
    let map: serde_json::Value = match serde_json::from_str(&raw) { Ok(v) => v, Err(_) => return Ok(false) };
    let claim_id = map.get("claim_id").and_then(|v| v.as_str()).unwrap_or("");
    if claim_id.is_empty() { return Ok(false) }
    if let Some(ts) = map.get("last_ask_at").and_then(|v| v.as_str()) {
        if let Ok(at) = chrono::DateTime::parse_from_rfc3339(ts) {
            if chrono::Local::now().signed_duration_since(at).num_milliseconds() < 15_000 { return Ok(false) }
        }
    }
    let claim = match store.get_claim(claim_id) { Some(c) => c, None => return Ok(false) };
    if claim.stage_to == STAGE_CLOSED || !claim.task_name.starts_with("lead:") { return Ok(false) }
    let mut ctx = Ctx::new(store.clone(), false)?;
    sync_reply_field(&mut ctx, &claim, text);
    Ok(true)
}

// lead 单任务：开工建一条带 `lead:` 前缀的任务，绑本次会话。
// project 从本地 .tba/project 绑定读；没绑定就报错（先 tba create）。
// 幂等：同一会话（agent）已有活动 lead claim 就复用，换标题也不新建新任务。
pub fn lead_start(store: &Store, title: &str) -> Result<TakeResult, String> {
    if !title.starts_with("lead:") {
        return Err("lead 任务标题必须以 lead: 开头".into());
    }
    let pid = read_project_binding().ok_or("没绑定项目，先 tba create")?;
    let agent = current_agent();
    // 同会话只保留一条 lead 任务：已有活动的就原样返回，--text 的新标题不生效
    // （不改标题，避免标题漂移把幂等键冲掉）。
    if let Some(c) = find_active_lead(store, &agent) {
        let list_now = if c.project_id == pid {
            Ctx::new(store.clone(), false)
                .map(|mut ctx| ctx.task_list_name(&pid, &c.task_id))
                .unwrap_or_default()
        } else {
            String::new()
        };
        if let Ok(sid) = std::env::var("DSH_SESSION_ID") {
            record_lead_session(store, sid.trim(), &c, None);
        }
        return Ok(TakeResult {
            claim: c,
            warnings: Vec::new(),
            existed: true,
            list_now,
        });
    }
    // start 内部已 sweep 回收死会话。start 的幂等键只有 title（不比 agent），
    // 别的会话占着同名 lead 任务时加会话后缀，避免跨会话复用同一条 lead task。
    let title = if store
        .active_claims()
        .into_iter()
        .any(|c| c.task_name == title && c.agent != agent)
    {
        format!("{title} [{agent}]")
    } else {
        title.to_string()
    };
    let result = start(store, &pid, &title, "", &agent)?;
    if let Ok(sid) = std::env::var("DSH_SESSION_ID") {
        record_lead_session(store, sid.trim(), &result.claim, None);
    }
    Ok(result)
}

// 本次会话是否已有活动 lead 任务。lead_start / lead_report 共用这一份判定：
// 按 agent 隔离，已结束的 claim 不算。
pub(crate) fn find_active_lead(store: &Store, agent: &str) -> Option<Claim> {
    store
        .active_claims()
        .into_iter()
        .find(|c| c.agent == agent && c.task_name.starts_with("lead:"))
}

// lead 汇报：不再写 lead task 备注（备注由 bridge 统一维护，最后一行是用量），
// 汇报正文走邮件 +「待回复」字段；标准收尾问题静默调 ask（不发邮件）——任务转「已解决」，
// 且不会触发自定义问题里 1/2 保留号的校验。要用户拍板必须另发 ask -q。
pub fn lead_report(store: &Store, content: &str) -> Result<Claim, String> {
    let content = content.trim();
    if content.is_empty() {
        return Err("lead 汇报内容不能为空".into());
    }
    // 优先按当前会话绑定的 task id 找 lead：即使它已在「已完成」列，也复用那一条，
    // 绝不因为 find_active_lead 看不见就另建一条、把状态改到别的任务上。
    let bound_project = read_project_binding().unwrap_or_default();
    let lead = match lead_claim_by_binding(store, &bound_project)
        .or_else(|| find_active_lead(store, &current_agent()))
    {
        Some(c) => c,
        None => lead_start(store, &lead_title())?.claim,
    };
    let body = format!(
        "**📋 lead 汇报（任务已转已解决；回 1 升级为已完成，并连带收尾同会话的待回复/僵尸任务）**\n\n{content}"
    );
    // lead report 走 --done 语义但不发邮件：要用户拍板必须另发 ask -q。
    // 报告正文通过 report 参数交给 ask_with_report：它会把 last_note 设为报告，
    // 并把同一份正文同步进「待回复」字段，同时把绑定的 lead 拉回「已解决」。
    // 之前这里又开两个 Ctx 重复做同样的 stage/reply 联动，多花十几秒 RPC，删掉。
    ask_with_report(store, &lead.claim_id, DONE_QUESTION, Some(&body), None, false)
}

// 回 1 联动收尾：按收尾的是谁，决定收哪些 peer。
//   lead task（标题 lead:）回 1  -> 收挂在它名下的子任务（parentTaskId == lead task_id）；
//   子代理（TaskState.tag = aN/agent-N）回 1 -> 只收同一个标签的任务。
// 收尾范围只挑进行中/待回复/已解决，一律落到 STAGE_CLOSED（已完成）——用户回 1
// 就是授权收尾，断线/僵尸 peer 也一样，不再让它们赖在终态外。
// 自己的那条不入列：由 aggregator 正常 finish。单个失败只记错误继续。
// lead 额外扫远端「已解决」列里本地无 claim 的普通任务；普通回 1 不扫。
//
// tag 存在 TaskState.tag（按 task_id 键），不再写 claim.note；parentTaskId 从远端 task.query 补查。
pub fn lead_finalize_peers(store: &Store, closing_claim_id: &str) -> Result<Vec<String>, String> {
    let closing = match store.get_claim(closing_claim_id) {
        Some(c) => c,
        None => return Ok(Vec::new()),
    };
    let is_lead = closing.task_name.starts_with("lead:");
    // lead 收挂着自己名下的子任务；子代理收同 agent-N。两者都不收自己。
    let tag = store.agent_tag(&closing.task_id);
    if !is_lead && !is_agent_tag(tag.trim()) {
        return Ok(Vec::new()); // 既不是 lead 也没 agent tag：普通任务，不联动
    }
    let mut out = Vec::new();
    let claims = store.load_claims();
    let known_tasks: std::collections::HashSet<String> =
        claims.iter().map(|c| c.task_id.clone()).collect();
    // 子任务建在 lead 下（start_with_parent），以远端 parentTaskId 为准。
    // 接口不返回 parentTaskId 时退回旧的同 agent 口径，别把子任务漏掉。
    let mut parents: std::collections::HashMap<String, String> = if is_lead {
        let ids: Vec<String> = claims.iter().map(|c| c.task_id.clone()).collect();
        Ctx::new(store.clone(), false)
            .and_then(|mut ctx| read_task_notes_with_parents(&mut ctx, &ids))
            .map(|rows| rows.into_iter().map(|(id, _, p)| (id, p)).collect())
            .unwrap_or_default()
    } else {
        std::collections::HashMap::new()
    };
    // 远端没回 parentTaskId（或建子任务时父已终态被拒）时，用 task-state 里本地记下的父关系。
    if is_lead {
        for c in &claims {
            if parents.get(&c.task_id).map_or(true, |p| p.is_empty()) {
                if let Some(st) = store.task_state(&c.task_id) {
                    if !st.parent.trim().is_empty() {
                        parents.insert(c.task_id.clone(), st.parent.trim().to_string());
                    }
                }
            }
        }
    }
    for c in claims {
        if c.claim_id == closing_claim_id {
            continue;
        }
        let in_scope = if is_lead {
            match parents.get(&c.task_id) {
                Some(p) if !p.is_empty() => p == &closing.task_id,
                _ => c.agent == closing.agent,
            }
        } else {
            store.agent_tag(&c.task_id).trim() == tag.trim()
        };
        if !in_scope {
            continue;
        }
        if c.stage_to != STAGE_WAIT && !c.running() && c.stage_to != STAGE_DONE {
            continue;
        }
        match close_claim(store, &c.claim_id) {
            Ok(_) => out.push(format!("已完成: {}", c.task_name)),
            Err(e) => out.push(format!("收尾 {}（{}）失败: {e}", c.claim_id, c.task_name)),
        }
    }
    if is_lead {
        out.extend(close_claimless_done_tasks(store, &closing.project_id, &known_tasks));
    }
    Ok(out)
}

// lead 回 1 时把远端「已解决」列里本地无 claim 的普通任务也升级为已完成。
// 只扫已解决列：其它状态/列归各任务自己；skill/mem 不参与任务生命周期。
fn close_claimless_done_tasks(
    store: &Store,
    project_id: &str,
    known_tasks: &std::collections::HashSet<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut ctx = match Ctx::new(store.clone(), false) {
        Ok(c) => c,
        Err(e) => return vec![format!("远端已解决 claimless 收尾跳过（Ctx 失败）: {e}")],
    };
    let done_list = ctx.tb.cfg.tasklist_done.clone();
    let closed_list = ctx.tb.cfg.tasklist_closed.clone();
    let list_id = match ctx.task_lists(project_id) {
        Ok(lists) => match lists.into_iter().find(|l| l.name == done_list) {
            Some(l) => l.id,
            None => return vec![format!("远端已解决 claimless 收尾跳过: 项目缺少「{done_list}」列")],
        },
        Err(e) => return vec![format!("远端已解决 claimless 收尾跳过: {e}")],
    };
    let tasks = match ctx.list_tasks_in_list(project_id, &list_id) {
        Ok(t) => t,
        Err(e) => return vec![format!("远端已解决 claimless 收尾失败: {e}")],
    };
    let stages = match ctx.ensure_stages(project_id) {
        Ok(s) => s,
        Err(e) => return vec![format!("远端已解决 claimless 收尾失败: {e}")],
    };
    let closed = match ctx.find_stage(&stages, STAGE_CLOSED).cloned() {
        Some(s) => s,
        None => return vec!["远端已解决 claimless 收尾失败: 缺少「已完成」阶段".into()],
    };
    let skip_states = [SKILL_STATE, MEMORY_STATE];
    for task in tasks {
        if known_tasks.contains(&task.id) {
            continue;
        }
        let state = stages.iter()
            .find(|s| s.id == task.stage_id)
            .map(|s| s.name.as_str())
            .unwrap_or_default();
        if skip_states.contains(&state) {
            continue;
        }
        match ctx.move_task_if_changed(&task.id, &task.stage_id, &closed)
            .and_then(|_| ctx.move_to_list(&task.id, project_id, &closed_list).map(|_| ()))
        {
            Ok(()) => out.push(format!("已完成 claimless: {}", task.title)),
            Err(e) => out.push(format!("远端已解决 claimless 收尾 {}（{}）失败: {e}", task.id, task.title)),
        }
    }
    out
}

// CLI `tba done <lead>` 的联动收尾：跟聚合器回 1 一致，收尾 lead 自己之前
// 先收同会话子任务。只对 lead 任务生效，失败只记错误不中断主任务收尾。
pub fn finalize_lead_on_cli_done(store: &Store, claim_id: &str) {
    let is_lead = store
        .get_claim(claim_id)
        .map(|c| c.task_name.starts_with("lead:"))
        .unwrap_or(false);
    if !is_lead {
        return;
    }
    match lead_finalize_peers(store, claim_id) {
        Ok(peers) if !peers.is_empty() => {
            eprintln!("回1联动收尾: {}", peers.join("；"));
        }
        Ok(_) => {}
        Err(e) => eprintln!("回1联动收尾失败: {e}"),
    }
}

// wait() 旧路径回 1 时调：联动收尾 + 打印。错误只提示不影响自己 finish。
fn finalize_on_close(store: &Store, claim_id: &str) {
    match lead_finalize_peers(store, claim_id) {
        Ok(peers) if !peers.is_empty() => eprintln!("… {claim_id} 回1联动收尾: {}", peers.join("；")),
        Ok(_) => {}
        Err(e) => eprintln!("回1联动收尾失败: {e}"),
    }
}

// 到「待回复」时给客户发邮件。
//
// 主题里带 `[TB <task_id>]` 是收信侧的匹配标记：客户直接回复（保留主题）时，
// tb wait 就能从信箱里认出这是哪条任务的回信。
//
// 返回 Err 而不是静默吞掉：发信失败必须让调用方写进任务备注。
// 以前只 eprintln! 一行，agent 把 ask 丢后台时那行字谁也看不见，
// 用户就会一直纳闷「怎么没收到邮件」。
// 重发某条任务的通知邮件。
//
// 两个用途：
//   ① 之前发信失败过（smtp_from 填错 / 网络断了 / 邮箱满了），补一封；
//   ② 你想在邮箱里再要一份完整上下文，不想翻网页。
//
// 只发信，不动任务状态——它本来就在「待回复」，重发一次不该把它再挪一遍。
pub fn resend_mail(store: &Store, claim_id: &str) -> Result<String, String> {
    let claim = store
        .get_claim(claim_id)
        .ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))?;
    let cfg = store.load_config();
    if !cfg.mail_on_ask {
        return Err("mail_on_ask 是关的，不会发通知信。要发就先把开关打开".into());
    }
    let question = if claim.question.trim().is_empty() {
        DONE_QUESTION
    } else {
        &claim.question
    };
    let suffix = unfinished_count_suffix(store, &claim.project_id);
    notify_by_mail(store, &cfg, &claim, question, &claim.last_note, &suffix)?;
    Ok(cfg.mail_to.clone())
}

// 邮件正文只放「本次处理内容」+ 问题 + 回复要求 + 链接。
// 不放累积的整条任务备注：那边有历次会话的内容，还有 1/2/3+ 选项说明，
// 被客户端引用回来会干扰回信解析。
// 第一行一律是「---」开头的标题行：客户端把原邮件平铺进回信时，
// ops::strip_reply_noise 在这里截断，引用里的数字不会被误认成用户的选择。
fn mail_body(store: &Store, claim: &Claim, question: &str, work: &str, unfin_suffix: &str) -> String {
    let work = work.trim();
    // 首行必须是 --- 标题行：strip_reply_noise 靠它截断回信里的引用。
    // 用户看邮件主题时能分清是哪个子代理在等他，正文再标一次来源。
    let source = mail_source_tag(store, claim);
    let source_line = if source.is_empty() {
        if claim.task_name.starts_with("lead:") {
            "---------- 来源 ----------\n\nlead 单任务\n\n".to_string()
        } else {
            String::new()
        }
    } else {
        format!("---------- 来源 ----------\n\n{source}\n\n")
    };
    let block = if work.is_empty() {
        String::new()
    } else {
        format!("---------- 本次处理内容 ----------\n\n{work}\n\n")
    };
    let suffix_line = if unfin_suffix.trim().is_empty() {
        String::new()
    } else {
        format!("\n\n{}", unfin_suffix.trim())
    };
    format!(
        "{source_line}{block}---------- 需要你确认 ----------\n\n{q}\n\n\
         请只回一个数字 1/2/3+。不要保留引用原文，不要写其它内容。\n\n\
         链接：https://www.teambition.com/task/{task}\n\n\
         直接回复本邮件即可（请保留标题里的 [TB {cid}]，否则认不出是哪条任务）。{suffix_line}",
        block = block,
        q = question.trim(),
        task = claim.task_id,
        cid = claim.task_id,
        suffix_line = suffix_line,
    )
}

// 子代理 tag 存在 TaskState.tag（按 task_id 键），本地 task_name 不带 agent-N。
// 邮件主题/正文靠这里把 tag 拼回去，用户回信时才知道是哪个子代理在等。
fn mail_source_tag(store: &Store, claim: &Claim) -> String {
    let tag = store.agent_tag(&claim.task_id);
    if is_agent_tag(tag.trim()) { tag.trim().to_string() } else { String::new() }
}

// 发件显示名：子代理 tag > lead: > 无（回落 cfg.smtp_from）。
// lead 单任务不会被打 agent tag，两者互斥；这里仍按 tag 优先写，稳。
fn mail_from_name(store: &Store, claim: &Claim) -> Option<String> {
    let tag = mail_source_tag(store, claim);
    if !tag.is_empty() {
        return Some(tag);
    }
    if claim.task_name.starts_with("lead:") {
        return Some("lead:".to_string());
    }
    None
}

// 主题里的 [TB <task_id>] 是收信侧路由 marker，绝不能动；只在短名前面加 tag。
fn mail_subject(store: &Store, claim: &Claim) -> String {
    let short: String = claim
        .task_name
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(40)
        .collect();
    let tag = mail_source_tag(store, claim);
    let prefix = if tag.is_empty() {
        String::new()
    } else {
        format!("{tag}: ")
    };
    format!("[TB {}] 需要你确认：{prefix}{short}", claim.task_id)
}

fn notify_by_mail(
    store: &Store,
    cfg: &Config,
    claim: &Claim,
    question: &str,
    work: &str,
    unfin_suffix: &str,
) -> Result<(), String> {
    // 用户主动关的，不算失败。
    if !cfg.mail_on_ask {
        return Ok(());
    }
    if !crate::mail::can_send(cfg) {
        return Err("邮件没配全：缺 SMTP 主机或收件人".to_string());
    }
    let subject = mail_subject(store, claim);
    let body = mail_body(store, claim, question, work, unfin_suffix);
    let from_name = mail_from_name(store, claim);
    match crate::mail::send(cfg, &subject, &body, from_name.as_deref()) {
        Ok(()) => {
            eprintln!("已发邮件通知: {}", cfg.mail_to);
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// ask -q 的第二条投递通道：枚举 mortis-lead MMKV 里已 print 的会话，
/// 按各自的 sessionId 把问题 POST 到 /tba-bridge/wake。
/// 与邮件监听回传链路兼容：沿用 wake payload 的 taskId/role，不另立协议；
/// 单条失败只告警，不影响其它会话与 ask 本身。
pub fn notify_printed_sessions(store: &Store, claim: &Claim, question: &str) {
    let sessions = crate::mortis_binding::print_sessions();
    if sessions.is_empty() { return }
    for p in sessions {
        match post_wake_request_to_session(
            &store.root, &p.session, &claim.task_id, question, "ask", "mortis-task", None,
        ) {
            Ok(()) => eprintln!("已向 print 会话投递问题：lead{} {}", p.n, p.session),
            Err(e) => eprintln!("⚠ print 会话投递失败（lead{} {}）：{e}", p.n, p.session),
        }
    }
}

// 继续：读回用户在任务里的回复，未完成 -> 进行中（仍在列2）。
pub fn resume(store: &Store, claim_id: &str) -> Result<(Claim, Vec<CommentInfo>), String> {
    let claim = store
        .get_claim(claim_id)
        .ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))?;
    if claim.ended() {
        return Err(format!("任务已经收尾（{}），不用继续", claim.stage_to));
    }
    if claim.stage_to == STAGE_TODO {
        return Err(format!(
            "任务已被退回队列（{}），要接着做请用 tba take 重新接单",
            claim.stage_to
        ));
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    let stages = ctx.ensure_stages(&claim.project_id)?;
    let doing = ctx
        .find_stage(&stages, STAGE_DOING)
        .ok_or("缺少「进行中」阶段")?
        .clone();

    // 只读「提问之后」的评论。ask_at 用的是服务端时间戳，避免本地时钟漂移。
    let ask_at = store.ask_at(&claim.task_id);
    let comments = ctx.read_comments(&claim.task_id).unwrap_or_default();
    let replies: Vec<CommentInfo> = if ask_at.is_empty() {
        comments
    } else {
        comments
            .into_iter()
            .filter(|c| ts_after(&c.created, &ask_at))
            .collect()
    };

    let cur = ctx
        .task_info(&claim.task_id)
        .map(|t| t.stage_id)
        .unwrap_or_default();
    ctx.move_task_if_changed(&claim.task_id, &cur, &doing)?;
    let _ = ctx.move_to_list(
        &claim.task_id,
        &claim.project_id,
        &ctx.tb.cfg.tasklist_claim.clone(),
    );

    store.patch_claim(claim_id, |c| {
        c.stage_from = STAGE_WAIT.to_string();
        c.stage_to = STAGE_DOING.to_string();
    })?;
    // 清掉 ask_at，避免下次读到这一轮的旧回复。
    store.clear_ask_at(&claim.task_id)?;
    // 球回到 agent 这边，「待回复」字段不该再挂着上一轮的问题。
    sync_reply_field(&mut ctx, &claim, "");
    let c = store
        .get_claim(claim_id)
        .ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))?;
    Ok((c, replies))
}

// ---- 待回复清单 ----
//
// 远程时最怕的不是「回不去」，是「球在你那而你不知道」。
// inbox 把所有在等你回复的任务按等得最久的排前面，一眼看出卡了几件。
pub fn inbox(store: &Store, only_agent: Option<&str>) -> Vec<Claim> {
    let mut v: Vec<Claim> = store
        .active_claims()
        .into_iter()
        .filter(|c| c.stage_to == STAGE_WAIT)
        .filter(|c| match only_agent {
            Some(a) => c.agent == a,
            None => true,
        })
        .collect();
    // ask_at 是服务端时间戳，字符串比较等价于时间比较；空的排最后。
    let ask_map: std::collections::HashMap<String, String> = v
        .iter()
        .map(|c| (c.claim_id.clone(), store.ask_at(&c.task_id)))
        .collect();
    v.sort_by(|a, b| {
        let aa = ask_map.get(&a.claim_id).map(String::as_str).unwrap_or("");
        let bb = ask_map.get(&b.claim_id).map(String::as_str).unwrap_or("");
        match (aa.is_empty(), bb.is_empty()) {
            (true, true) => std::cmp::Ordering::Equal,
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (false, false) => aa.cmp(bb),
        }
    });
    v
}

pub fn task_url(task_id: &str) -> String {
    format!("https://www.teambition.com/task/{task_id}")
}

/// 项目页链接。跟 task_url 同一站点约定，见 config::PROJECT_URL_PREFIX。
pub fn project_url(project_id: &str) -> String {
    format!("{PROJECT_URL_PREFIX}{project_id}")
}

/// `ensure_tasklists` 的结果。调用方据此决定「报功」还是「让用户手动兜底」。
#[derive(Debug, Default, Clone)]
pub struct TasklistResult {
    /// 补完之后服务端实际有的列名；查询失败时为空。
    pub names: Vec<String>,
    /// 这次真正新建出来的列名。
    pub created: Vec<String>,
    /// 这次从数字列改成中文名的列，形如 `1→未完成`。
    pub renamed: Vec<String>,
    /// 失败原因。空 = 全部搞定。
    pub errors: Vec<String>,
}

impl TasklistResult {
    pub fn ready(&self) -> bool {
        let refs: Vec<&str> = self.names.iter().map(String::as_str).collect();
        tasklists_ready(&refs)
    }
    pub fn ok(&self) -> bool {
        self.errors.is_empty() && self.ready()
    }
    /// 查询完全没结果（连列清单都没拿到），跟「列不齐」要分开说。
    pub fn unknown(&self) -> bool {
        self.names.is_empty() && !self.errors.is_empty()
    }
}

/// 项目链接 + 看板列状态，create / go / init 共用这一份，免得说法漂移、漏给链接。
///
/// 新版 MCP 有 `task-list-create` / `task-list-update-name`，正常路径是 tba
/// 自动补齐 6 个中文列（含「记忆」）、并把老数字列改名；这段只在「没完全成功」时才给手动步骤。
///
/// `verbose=false`（每次 `tba go`）：全齐且没动过就返回空串，不刷屏。
/// `verbose=true`（create / init）：总给项目链接和状态，建完项目人需要这条链接。
pub fn tasklist_guidance(project_id: &str, r: &TasklistResult, verbose: bool) -> String {
    if !verbose && r.ok() && r.created.is_empty() && r.renamed.is_empty() {
        return String::new();
    }
    let mut s = format!(
        "\n===== Teambition 项目 =====\n项目链接: {}\n",
        project_url(project_id)
    );
    s.push_str(&format!(
        "（链接打不开就从 Teambition 首页进项目；项目 id: {project_id}）\n"
    ));

    if !r.created.is_empty() {
        s.push_str(&format!(
            "✓ 已自动补齐看板列: {}（新建 {} 个）\n",
            r.created.join(", "),
            r.created.len()
        ));
    }
    if !r.renamed.is_empty() {
        s.push_str(&format!(
            "✓ 已把数字列改成中文状态名: {}\n",
            r.renamed.join(", ")
        ));
    }
    if r.ok() {
        s.push_str("✓ 6 个看板列已齐全（未完成/进行中/待回复/已解决/已完成/记忆），不用手动建。\n");
        return s;
    }

    if !r.errors.is_empty() {
        s.push_str("✗ 自动补列没完全成功:\n");
        for e in &r.errors {
            s.push_str(&format!("  - {e}\n"));
        }
    }
    if !r.unknown() {
        let refs: Vec<&str> = r.names.iter().map(String::as_str).collect();
        s.push_str(&format!(
            "当前看板列: {}\n",
            if refs.is_empty() {
                "(无)".to_string()
            } else {
                refs.join(", ")
            }
        ));
        let missing: Vec<&str> = TASKLIST_WANT
            .iter()
            .copied()
            .filter(|w| !refs.contains(w))
            .collect();
        if !missing.is_empty() {
            s.push_str(&format!("还缺: {}\n", missing.join(", ")));
        }
    }
    s.push_str(
        "\n===== 兜底：手动补这 6 个看板列 =====\n\
         打开上面的项目链接 → 看板 → 新建 6 个任务列表，前 5 个名字直接用工作流状态名，第 6 个叫「记忆」：\n\
           未完成  （队列：还没人接的任务）\n\
           进行中  （agent 正在干）\n\
           待回复  （等你在 Teambition 评论回复）\n\
           已解决  （已完成，待确认）\n\
           已完成  （关闭 / 作废）\n\
           记忆    （mem/skill 用途任务，不放待办）\n\
         老项目里若还叫 1、2、3、4、5，把列名直接改成对应的中文名，别另建一列。\n\
         补不齐时 tba 只改状态、移列会静默跳过，请按上面步骤手动补。\n\
         补好后重跑 `tba go` 或 `tba init --project <id>`，tba 会自动再试一次。\n",
    );
    s
}

// 同步等待：agent 挂在会话里等用户回复 ----
//
// 为什么需要它：WorkBuddy 这类会话没有对外 CLI 入口，外部没法把 agent「叫醒」。
// 所以只能让会话自己别结束——agent 在会话里跑一条阻塞命令，一直等到用户在
// Teambition 上评论为止。读到评论就顺手把状态推回「进行中 + 列2」并返回正文，
// 用户不需要再回到会话里补一句「继续」。
//
// 时间约束：Bash 工具单次上限 600 秒，超了会被 auto-background，agent 就拿不到
// 结果了。所以单轮默认 540 秒**主动返回**，由 agent 文案规定「超时再跑一轮」。
// ---- 待回复的数字协议（用户 2026-11-09 改）----
//
// 用户在看板/评论里回复数字，tb 直接按数字动作，**不让 agent 解释再执行**：
//   1 = 收尾 → 「已完成」+ 列5（进行中/待回复/已解决回 1 都一样）
//   2 = 先写项目记忆 → 列2，agent 写完再进待回复
//   3+ = 有问题，选项由 agent 在问题里自定义 → 列2
//   非数字 = 按原文理解 → 列2
//   0 = 已废弃，按原文处理，不收尾（防旧习惯误收尾）
//
// **只有 1 收尾，其余一律回列2。**
//
// **1/2 是系统保留号，agent 自定义问题（ask -q）里不许拿它们当选项编号**，
// 自定义选项一律从 3 起编号。否则用户回 1 会被 tb 直接收尾、回 2 会被当成
// 写记忆，agent 写在问题里的语义根本到不了 agent 手上。
//
// 为什么 tb 执行而不是 agent 执行：这是**流程**不是**判断**。让 agent 解释数字
// 再跑 done，中间有几十种出错方式（理解错、忘改列、先汇报再改导致状态错乱）。
// 而用户回复 1 就是明确授权，tb 只是执行用户的指令，不违反「收尾权在用户」。
#[derive(Clone, Debug, PartialEq)]
pub enum ReplyAction {
    // 1：收尾到「已完成」+ 列5
    Closed,
    // 2：先写项目记忆，写完再进待回复
    Summarize,
    // 3+：有问题，agent 自定义的选项
    Custom(u32),
    // 非数字、废弃的 0 或有歧义，交给 agent 读原文
    Free,
}

impl ReplyAction {
    pub fn tag(&self) -> String {
        match self {
            ReplyAction::Closed => "fin".to_string(),
            ReplyAction::Summarize => "summarize".to_string(),
            ReplyAction::Custom(n) => format!("custom n={n}"),
            ReplyAction::Free => "free".to_string(),
        }
    }

    // 落盘/唤醒用的紧凑分类：fin / summarize / custom:N / free。
    // fin = 用户回 1 请求收尾（动作），与阶段「已完成」区分开。
    pub fn event_tag(&self) -> String {
        match self {
            ReplyAction::Closed => "fin".to_string(),
            ReplyAction::Summarize => "summarize".to_string(),
            ReplyAction::Custom(n) => format!("custom:{n}"),
            ReplyAction::Free => "free".to_string(),
        }
    }

    // 对应的数字。Free 没有数字（用户没回数字 / 回了废弃的 0）。
    pub fn num(&self) -> Option<u32> {
        match self {
            ReplyAction::Closed => Some(1),
            ReplyAction::Summarize => Some(2),
            ReplyAction::Custom(n) => Some(*n),
            ReplyAction::Free => None,
        }
    }
}

// 剥离引用/转发/任务备注，只留用户新增文本。
//
// 邮件回信常带整封原始邮件（含 1/2/3+ 选项说明、任务备注、链接），
// 不剥掉就会从引用里抽出错误的数字，把任务误收尾。
// 两通道共用：Teambition 评论、邮件回信写成评论后的文本，都先过这里。
pub fn strip_reply_noise(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        // 工具自己加的标记行：跳过，不算用户的话。
        if t.starts_with("（邮件回复）") || t.starts_with("[TB ") {
            continue;
        }
        // 邮件落款：QQ 邮箱客户端回信常带 `RR` + 自己的邮箱地址两行，
        // 不是用户回复内容，必须剥掉，否则会带进 feed / events 误导。
        if t == "RR" || t.eq_ignore_ascii_case("rr") {
            continue;
        }
        if t.contains('@')
            && (t.contains(".com") || t.contains(".cn") || t.contains(".net") || t.contains(".org"))
            && t.chars().filter(|c| *c == '@').count() == 1
            && t.len() <= 60
        {
            continue;
        }
        let low = t.to_ascii_lowercase();
        // 引用/转发边界。命中就截断，后面全部丢掉。
        // 通知邮件第一行特意用「--- 问题 ---」：客户端把原邮件平铺进回信时，
        // 这行就是引用区的第一行，能在这里截断。
        if t.starts_with('>')
            || t.starts_with('＞')
            || t.starts_with("---")
            || t.starts_with("___")
            || t.starts_with("====")
            || low.starts_with("from:")
            || low.starts_with("to:")
            || low.starts_with("sent:")
            || low.starts_with("subject:")
            || low.starts_with("date:")
            || low.starts_with("cc:")
            || (low.starts_with("on ") && low.contains("wrote:"))
            || t.starts_with("发件人")
            || t.starts_with("收件人")
            || t.starts_with("抄送")
            || t.starts_with("发送时间")
            || t.starts_with("主题")
            || t.starts_with("日期")
            || t.contains("原始邮件")
            || t.contains("original message")
            || t.contains("任务备注")
            || t.contains("写道")
            || t.contains("wrote:")
            || t.starts_with("链接：")
            || t.starts_with("链接:")
            || t.starts_with("请只回一个数字")
            || t.starts_with("直接回复本邮件")
            || low.starts_with("http://")
            || low.starts_with("https://")
        {
            break;
        }
        out.push(t);
    }
    out.join("\n")
}

// 动作号只在「整条回复恰好一个数字字符」时成立。
// strip_reply_noise 已剥掉引用/落款/标记；之后 trim 掉空白，剩下必须是
// 恰好一个数字（半角 0-9 或全角 ０-９），别的字符一律不算。
// 不兼容旧习惯：1. / 1、 / （1） / 1 和 2 都做了 / 测试中途唤醒1 / 2026
// 全部按自由文本处理——只有干净的单个 1 / 2 / 3 才是动作号。
// 返回 (数字, 数字在 added 中的字节范围)。
fn pure_reply_digit(added: &str) -> Option<(u32, std::ops::Range<usize>)> {
    let t = added.trim();
    if t.is_empty() {
        return None;
    }
    let mut cs = t.chars();
    let c = cs.next()?;
    if cs.next().is_some() {
        return None; // 不止一个字符
    }
    let n = if c.is_ascii_digit() {
        (c as u32) - ('0' as u32)
    } else if ('０'..='９').contains(&c) {
        (c as u32) - ('０' as u32)
    } else {
        return None;
    };
    // range 回到 added 的字节下标：parse_reply 用它切 &str
    let start = added.find(t)?;
    Some((n, start..start + t.len()))
}

// 两通道共用的数字解析。只有整条回复是单个数字时才返回 Some。
pub fn parse_reply_num(text: &str) -> Option<u32> {
    pure_reply_digit(&strip_reply_noise(text)).map(|(n, _)| n)
}

// 解析用户回复。返回 (动作, 去掉数字后的正文)。
// 严格规则：整条回复恰好一个数字（可带首尾标点/落款）才判动作号；
// 其余一律自由文本，原文交回 agent，绝不因正文带数字而误收尾。
pub fn parse_reply(text: &str) -> (ReplyAction, String) {
    let added = strip_reply_noise(text);
    let Some((n, range)) = pure_reply_digit(&added) else {
        return (ReplyAction::Free, added);
    };
    let mut body = String::with_capacity(added.len());
    body.push_str(&added[..range.start]);
    body.push_str(&added[range.end..]);
    let body = body
        .trim_matches(|c: char| {
            c.is_whitespace() || ".,。，、:：;；)）]】(((【「『".contains(c)
        })
        .trim()
        .to_string();
    // 0 已废弃：按原文处理、不收尾，原文（含 0）原样交回 agent。
    if n == 0 {
        return (ReplyAction::Free, added);
    }
    let act = match n {
        1 => ReplyAction::Closed,
        2 => ReplyAction::Summarize,
        _ => ReplyAction::Custom(n),
    };
    (act, body)
}

pub enum WaitOutcome {
    // 读到回复。action=Closed 时任务已收尾；其余已推回「进行中 + 列2」
    Replied {
        claim: Claim,
        replies: Vec<CommentInfo>,
        action: ReplyAction,
        // 去掉数字前缀后的正文（有附言时给 agent 看）
        body: String,
        waited_secs: u64,
    },
    // 「执行中」期间收到用户回复：不改任务状态，只把原文交给 agent 决定。
    // 常驻监听继续轮询，聚合器发 HTTP wake 并让 bridge 唤醒会话。
    Noted {
        claim: Claim,
        replies: Vec<String>,
        waited_secs: u64,
    },
    // 这一轮没等到。只有 --once 会走到这里；常驻模式永不因超时退出。
    Timeout { claim: Claim, waited_secs: u64 },
    // 等待期间任务被别处收尾/退回了，别再等
    Gone {
        claim: Claim,
        stage: String,
        waited_secs: u64,
    },
}

// 常驻监听的「评论时间基准」。
//
// waiting 态用 ask_at（提问时刻）；running 态没有 ask_at，只能用「刚切进 running」
// 的时刻。不能偷懒用进程启动时刻：用户可能直接在会话窗回话 → agent 跑 tba reply
// 清掉 ask_at → 同一个监听进程从 waiting 切到 running，这时候拿几小时前的启动时刻
// 当基准，会把所有历史评论重放成「新回复」，反复误唤醒。
struct WatchBaseline {
    since: String,
    prev_ask: Option<bool>,
}

impl WatchBaseline {
    fn new() -> Self {
        Self {
            since: chrono::Local::now().to_rfc3339(),
            prev_ask: None,
        }
    }

    /// 返回本轮过滤评论用的时间基准。`now` 由调用方传，方便单测。
    fn observe(&mut self, has_ask: bool, ask_at: &str, now: &str) -> String {
        if self.prev_ask != Some(has_ask) {
            self.since = now.to_string();
            self.prev_ask = Some(has_ask);
        }
        if has_ask {
            ask_at.to_string()
        } else {
            self.since.clone()
        }
    }
}

// 给任务标题加子代理前缀：`a21:原标题`（兼容老 `agent-21:`）。
// 基于原标题、先剥掉已有的 aN / agent-N 前缀，保证重复派同一个 tag 不叠加、换 tag 能覆盖。
// tag 由主代理派活时给（tba 自己不知道 DSH 的子代理序号）。
pub fn agent_tagged_title(tag: &str, title: &str) -> String {
    let tag = tag.trim();
    if tag.is_empty() {
        return title.to_string();
    }
    let base = match title.split_once(':') {
        Some((head, rest)) if is_agent_tag(head) && !rest.is_empty() => rest,
        _ => title,
    };
    format!("{tag}:{base}")
}

// 派子代理时落标记：把 tag 写进 TaskState.tag（按 task_id 键）、改 Teambition 任务标题加前缀。
// 前缀永久保留（收尾不还原）。只动 Teambition 标题与 TaskState；不碰 task_name，
// 免得影响本地台账显示和 start() 按标题找 claim 的幂等逻辑。
pub fn apply_agent_tag(store: &Store, claim: &Claim, tag: &str) -> Result<(), String> {
    let tag = tag.trim();
    if tag.is_empty() {
        return Ok(());
    }
    let title = agent_tagged_title(tag, &claim.task_name);
    let mut ctx = Ctx::new(store.clone(), false)?;
    ctx.update_task_content(&claim.task_id, &title, "")?;
    store.set_agent_tag(&claim.task_id, tag)?;
    Ok(())
}

/// 找同项目里 TaskState.tag == tag 的活动 claim（进行中/待回复）。
/// lead: 任务靠 task_name 识别，不走这里（lead start 已有自己的幂等）。
pub fn find_active_claim_by_tag(store: &Store, project_id: &str, tag: &str) -> Option<Claim> {
    let tag = tag.trim();
    if tag.is_empty() || !is_agent_tag(tag) {
        return None;
    }
    let tagged: std::collections::HashSet<String> = store.task_ids_by_tag(tag).into_iter().collect();
    store.active_claims().into_iter().find(|c| {
        c.project_id == project_id
            && !c.task_name.starts_with("lead:")
            && tagged.contains(&c.task_id)
    })
}

/// aN -> task_id：只读 data/tag-map.json，完全不依赖 claim 台账。
/// task_new 建任务时落绑定；claim 被清理后依然能解析。
pub fn task_id_for_agent_tag(store: &Store, tag: &str) -> Option<String> {
    let sid = std::env::var("DSH_SESSION_ID").unwrap_or_default();
    task_id_for_agent_tag_for_session(store, tag, &sid)
}

/// 指定会话的 aN -> task_id：dispatch/reuse 只查本会话，绝不跨 owner。
pub fn task_id_for_agent_tag_for_session(store: &Store, tag: &str, session_id: &str) -> Option<String> {
    let tag = tag.trim();
    if !is_agent_tag(tag) { return None; }
    store.tag_binding_for_session(tag, session_id).and_then(|b| {
        let id = b.task_id.trim();
        if id.is_empty() { None } else { Some(id.to_string()) }
    })
}

fn agent_tag_number(tag: &str) -> Option<usize> {
    let t = tag.trim();
    if !is_agent_tag(t) { return None; }
    let digits = t.strip_prefix("agent-").or_else(|| t.strip_prefix('a'))?;
    digits.parse::<usize>().ok()
}

/// 新子代理按**owner/lead session** 从 a1 重新计数：只统计本会话创建/续派的 aN。
/// child_session_id 绝不计入——子代理第一次 ask 后会把它写好，旧口径会误判 aN 没用过。
/// 没有 session id 时退回旧口径，避开全局已用号，防止误覆盖别的会话绑定。
pub fn next_agent_tag(store: &Store) -> Result<String, String> {
    let map = store.load_tag_map();
    let current_sid = std::env::var("DSH_SESSION_ID").unwrap_or_default();
    let current = normalize_session_id(&current_sid);
    let claims = store.load_claims();
    let mut used_current = std::collections::HashSet::new();
    let mut used_all = std::collections::HashSet::new();

    for (key, b) in &map {
        if b.task_id.trim().is_empty() { continue; }
        let Some(n) = agent_tag_number(crate::store::Store::tag_from_map_key(key)) else { continue };
        used_all.insert(n);

        let mut owner = normalize_session_id(&b.session_id);
        // 防御：老数据若迁移失败但父 lead claim 还在，仍按当前会话计入。
        if owner.is_empty() {
            if let Some(st) = store.task_state(&b.task_id) {
                let parent = st.parent.trim();
                if !parent.is_empty() {
                    owner = claims
                        .iter()
                        .find(|c| c.task_id == parent && c.task_name.starts_with("lead:"))
                        .and_then(|c| c.task_name.strip_prefix("lead:"))
                        .map(str::trim)
                        .map(normalize_session_id)
                        .unwrap_or("");
                }
            }
        }
        if !current.is_empty() && owner == current {
            used_current.insert(n);
        }
    }

    if current.is_empty() {
        let mut n = used_all.iter().copied().max().unwrap_or(0) + 1;
        while used_all.contains(&n) { n += 1; }
        return if n > 999 {
            Err("全局 a1..a999 都已占用；请在 DSH 会话里派活或显式 --tag aN".to_string())
        } else {
            Ok(format!("a{n}"))
        };
    }
    let mut n = 1usize;
    while used_current.contains(&n) { n += 1; }
    if n > 999 {
        Err("本会话 a1..a999 都已占用；请显式 --tag aN 续派或先清理旧任务".to_string())
    } else {
        Ok(format!("a{n}"))
    }
}

/// 建任务时落 aN 绑定：tag -> task_id + 当前会话 id（owner）。
/// 子代理自己的 session_id 在它首次 ask 时回填（见 fill_child_session_if_any）。
pub fn record_task_tag_binding(store: &Store, tag: &str, task_id: &str, project_id: &str) {
    let session = std::env::var("DSH_SESSION_ID").unwrap_or_default();
    record_task_tag_binding_for_session(store, tag, task_id, project_id, Some(&session));
}

/// 显式会话版：owner 写发起派活的会话，不写 listener 自己的 sid。
pub fn record_task_tag_binding_for_session(
    store: &Store,
    tag: &str,
    task_id: &str,
    project_id: &str,
    session_override: Option<&str>,
) {
    let tag = tag.trim();
    if !is_agent_tag(tag) { return; }
    let session = session_override.unwrap_or("").trim();
    if let Err(e) = store.set_tag_binding(tag, task_id, session, project_id) {
        eprintln!("⚠ 记不下 aN 映射（tba ask <aN> 可能解析不到）: {e}");
    }
}

/// 子代理首次 ask 时把它自己的 session_id 回填到 child_session_id。
pub fn fill_child_session_if_any(store: &Store, task_id: &str) {
    if let Ok(sid) = std::env::var("DSH_SESSION_ID") {
        store.fill_tag_child_session(task_id, sid.trim());
    }
}

#[allow(dead_code)]
#[deprecated(note = "use fill_child_session_if_any")]
pub fn fill_tag_binding_session_if_any(store: &Store, task_id: &str) {
    fill_child_session_if_any(store, task_id);
}

/// 派子代理打 tag：代码保证同 aN（兼容 agent-N）在同项目只留一条活动 claim。
/// 有旧活动 claim 且不是自己 → 复用旧 claim（tag 仍在 TaskState），收掉新 claim，返回旧 claim；
/// 否则走原 apply_agent_tag，返回原 claim。
pub fn apply_agent_tag_reuse(
    store: &Store,
    claim: &Claim,
    tag: &str,
) -> Result<(Claim, bool), String> {
    let tag = tag.trim();
    if tag.is_empty() {
        return Ok((claim.clone(), false));
    }
    let existing = find_active_claim_by_tag(store, &claim.project_id, tag);
    let Some(old) = existing else {
        apply_agent_tag(store, claim, tag)?;
        return Ok((store.get_claim(&claim.claim_id).unwrap_or_else(|| claim.clone()), false));
    };
    if old.claim_id == claim.claim_id {
        return Ok((old, false));
    }
    // 合并：旧任务标题换成当前标题（去前缀后重新加 tag），tag 留在 TaskState。
    let base = claim
        .task_name
        .split_once(':')
        .filter(|(head, _)| is_agent_tag(head))
        .map(|(_, rest)| rest)
        .unwrap_or(&claim.task_name);
    let title = agent_tagged_title(tag, base);
    let mut ctx = Ctx::new(store.clone(), false)?;
    ctx.update_task_content(&old.task_id, &title, "")?;
    store.patch_claim(&old.claim_id, |c| c.task_name = title.clone())?;
    // 新 claim 直接本地收尾（不发邮件、不 ask），从活动台账移除。
    let _ = finish(store, &claim.claim_id, STAGE_DONE)?;
    Ok((store.get_claim(&old.claim_id).unwrap_or(old), true))
}

// ── 本地 brief 通道 ──────────────────────────────────────────────
// 简报不再写进 Teambition 备注（备注回归纯报告槽），由 `tba task new --text`
// 直接写到 data/briefs/<task_id>.md。bridge 按 task_id 读这个文件注入子代理。
// 文件不存在/空 = 没简报，DELEGATION_DENY 拒绝派活。
pub fn briefs_dir() -> std::path::PathBuf {
    crate::config::data_dir().join("briefs")
}

pub fn brief_path(task_id: &str) -> std::path::PathBuf {
    briefs_dir().join(format!("{}.md", safe_session_file_name(task_id)))
}

/// 把完整简报写到本地文件（覆盖式）。返回写入路径。
pub fn write_local_brief(task_id: &str, brief: &str) -> Result<std::path::PathBuf, String> {
    let text = brief.trim();
    if text.is_empty() { return Err("简报内容为空，不写 brief 文件".into()); }
    let path = brief_path(task_id);
    std::fs::create_dir_all(briefs_dir()).map_err(|e| format!("建 briefs 目录失败: {e}"))?;
    // 先写临时文件再 rename，避免 bridge 读到半截内容。
    let tmp = path.with_extension(format!("md.tmp.{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("写 brief 文件失败: {e}"))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("brief 文件改名失败: {e}"))?;
    Ok(path)
}

/// 清理 brief 文件（子代理完成 / 下次派活覆盖时调用）。不存在不算错。
pub fn remove_local_brief(task_id: &str) {
    let _ = std::fs::remove_file(brief_path(task_id));
}

pub fn subagent_brief(
    store: &Store,
    claim: &Claim,
    body: &str,
    skills: &[SkillItem],
) -> String {
    let cfg = store.load_config();
    let exe = prompt_exe_of(&cfg);
    let proj_name = store
        .load_projects_cache()
        .into_iter()
        .find(|(id, _)| id == &claim.project_id)
        .map(|(_, n)| n)
        .unwrap_or_else(|| claim.project_id.clone());
    let mut s = String::new();
    s.push_str(r#"===== 给子代理的任务简报（自包含，直接贴给 subagent）=====

"#);
    s.push_str(&format!("## 子任务：{}

", claim.task_name));
    s.push_str(&format!(
        "task_id:  {}
项目:    {}

{}

",
        claim.task_id, claim.project_id, LEAD_STATE_RULE
    ));
    if !body.trim().is_empty() {
        s.push_str("## 任务正文
");
        s.push_str(body.trim());
        s.push_str("

");
    }
    // 项目上下文（能力 + skill 索引）复用开工文案的同款内容，本地就能生成。
    s.push_str(&prompt_head(store, &claim.project_id, &proj_name, skills, None, false));
    s.push_str(&subagent_workflow_text(&exe, &claim.task_id));
    // 派活/提问/收尾规则已经全在 AGENTS.md 入口块里，简报再抄一遍纯浪费 token——
    // 每个子代理简报都要重发，重复的部分按份数计费。这里只留一行指路。
    s.push_str(&format!(
        "\n主代理：新子代理调 `tba_dispatch({{tag,title,brief}})`（tag 用 aN，续派同一子代理复用原 tag），bridge 自动激活 subagent；对用户只 `tba lead report --text \"<一句结论>\"`。Run tba agent-map before dispatch; assign by advice & sub-agent relevance. {}\n",
        LEAD_STATE_RULE
    ));
    s
}

/// 子代理专属流程说明：任务已认领，它自己用 CLI 走待回复交互 + 写备注 + 回报，不碰 done/close。
///
/// 长度有成本：每派一个子代理就重发一份，所以派活/提问/收尾这类**主代理规则**
/// 一律不在这里复述——它们已经在 AGENTS.md 入口块里，简报只留一行指路。
fn subagent_workflow_text(exe: &str, task_id: &str) -> String {
    format!(
        r##"## 你的职责（短协议）
0. 本任务 tag aN 与 task_id `{id}` 已写在简报头；bridge 已直接激活你（原子派活），别再回头拼派活回执或调 subagent。
1. 只改完成这个任务必须改的，遵循项目编码纪律（见上方上下文）。
2. 不写详情文件，不调任何 report 类命令（`{exe} ask --done --text` / `{exe} lead report` / status-report 查询）；bridge 会把你的最终答复自动写回任务备注并改状态。不写评论。
3. `{exe} ask` 的目标支持用 aN 代替 task_id（走 data/tag-map.json，不依赖 claim）。项目记忆（踩坑/决策）写云端用 `{exe} memory --project <id> --append "..." --section 踩坑`；别写本地 note.md，`tba mem` 只是任务状态。
4. 需要用户拍板才用 `{exe} ask <aN> -q "问题（纯文本选项，从 3 起编号）"`（转待回复）；交回不用 ask --done，bridge 写最终答复并改状态（已解决）。回复先 `{exe} reply <aN>` 再 `{exe} events <aN>` 读原话。
   提问只用 `{exe} ask -q`（转待回复）；别用 DSH `ask_user_question` 弹窗 / MCP `{exe} ask_user`（唤醒旧会话）。
5. **不要自己 done / close**：用户回 1 后由 tba serve 聚合器自动 finish。
6. 探查大文件先量行数、grep 定位、按行段读，别整份读几千行的大文件。
7. 结论只写在最终答复里；任务备注与状态由 bridge 自动更新，你不要碰。

## 通用能力：用到才读
`{exe} cap list` 看目录，要哪条再 `{exe} cap <名字>` 读正文（别全读）。

## 提交推送 / 上传 GitHub：只走 tba
- 提交推送 `{exe} git main -m "改了什么"`（推前 `{exe} git status`）；建/连仓库 `{exe} git create`；发版 `{exe} publish --tag vX.Y.Z`（先升 Cargo.toml 版本号，默认不等 CI，别加 `--watch`）。详情按需读 `{exe} cap git-main` / `{exe} cap git-create` / `{exe} cap release`。
- 不要自己拼 git remote/push、`git -c http.extraHeader`、找 token / 设 GH_TOKEN、配 SSH key、装 gh。凭据 tba 自己从 git 凭据管理器读；读不到就回报主代理问用户。

## 交回主代理
Final answer: ≤119 chars, conclusion only; no send_message. End turn
"##,
        exe = exe, id = task_id
    )
}

/// `forever = true` 时永不因超时返回，只有任务被收尾才退出。
/// `emit` 每读到一条回复调一次，打印摘要并决定是否结束监听：
/// 常驻监听（`--listen`）只有回复 1 才返回 true，其余返回 false 继续轮询。
/// 监听不随回复退出，执行中窗口的用户发言也不会漏。
pub fn wait(
    store: &Store,
    task_id: &str,
    timeout_secs: u64,
    interval_secs: u64,
    forever: bool,
    mut emit: impl FnMut(&WaitOutcome) -> bool,
) -> Result<WaitOutcome, String> {
    let mut claim = store
        .get_claim(task_id)
        .ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))?;
    if !claim.active() {
        // 已收尾/已回收：按「别处收尾」返回，agent 据此停止，不再报错。
        return Ok(WaitOutcome::Gone {
            stage: claim.stage_to.clone(),
            claim,
            waited_secs: 0,
        });
    }

    // 自愈：没 ask 过就跑 wait，说明 agent 忘了问。
    // 这时候用户既不知道要回什么，也没收到邮件。tb 替它补一次 ask：
    // 问题写进备注 + 状态转「待回复」+ 发邮件，然后按正常流程等回复。
    // 关掉 wait_auto_ask 就退回旧行为：只等外部收尾，不读评论。
    // 常驻模式是「纯监听」：agent 还在执行中时也可能挂着它，此时 ask_at 为空是正常的，
    // 绝不能反过来补一次提问（会擅自把任务推成「待回复」还发一封邮件）。
    // 自愈只留给 --once 的老路径，那儿本来就是「agent 忘了问」的补救。
    if store.ask_at(&claim.task_id).is_empty() && !forever && store.load_config().wait_auto_ask {
        match ask(store, task_id, DONE_QUESTION) {
            Ok(c) => {
                eprintln!(
                    "wait: 这个任务没 ask 过（agent 忘了问），已自动补一次：\
                     问题写进备注、状态转「{STAGE_WAIT}」、邮件已发。"
                );
                claim = c;
            }
            Err(e) => {
                eprintln!("wait: 自动补 ask 失败（{e}）。按「进行中」继续等外部收尾。");
            }
        }
    }

    let mut ctx = Ctx::new(store.clone(), false)?;
    let started = std::time::Instant::now();
    let interval = interval_secs.max(3);
    let timeout = timeout_secs.max(interval);
    let mut next_report = 300u64;
    // 邮件轮询节流：IMAP 一次往返比读评论贵，别跟评论一个频率。
    // 下限 5 秒，防止配置填 0/1 把邮箱服务器打成拒绝服务。
    let mail_poll = ctx.tb.cfg.mail_poll_secs.max(crate::config::MIN_MAIL_POLL_SECS);
    let mut last_mail = std::time::Instant::now() - std::time::Duration::from_secs(mail_poll);
    // 时间基准随「待回复 / 进行中」状态切换而重置，见 WatchBaseline 注释。
    let mut baseline = WatchBaseline::new();
    // 常驻监听读到一条回复后不再退出，同一状态里连发的评论得靠这个水位去重复唤醒。
    let mut last_comment_ts = String::new();
    // 执行中态收到的回复先攒着，攒到就交给 emit。
    let mut noted: Vec<String> = Vec::new();
    // IMAP 长连接：扫描状态（提问水位 + 已扫 UID）和 TLS 连接都跨轮保留。
    // 旧版每轮 connect+LOGIN+SELECT（实测十几到三十秒），是邮件慢的主因。
    let mut imap = crate::mail::ImapSession::new(
        ctx.tb.cfg.clone(),
        crate::mail::MailScan::with_watermark(crate::mail::load_watermark(
            &store.root,
            task_id,
        )),
    );
    // 这两个都是 Teambition MCP 往返，同步串行跑会把主循环拖到几十秒一轮，
    // 8 秒的邮件轮询就跟着变成 30 秒以上。它们本来也不需要 5 秒一次：
    // 手动收尾是低频动作，心跳超时阈值是 300 秒。
    let mut last_external = std::time::Instant::now() - std::time::Duration::from_secs(30);
    let mut last_beat = std::time::Instant::now() - std::time::Duration::from_secs(60);
    // 评论也是 MCP 往返，但比邮件低频得多：每 10 秒读一次即可，独立计时，
    // 别让它和邮件串到同一轮把邮件轮询拖慢。节流窗口内的新评论下次读时
    // 按 created 过滤一次性补回，不会漏。
    let mut last_comment_poll = std::time::Instant::now() - std::time::Duration::from_secs(10);
    const COMMENT_POLL_SECS: u64 = 10;
    loop {
        let loop_started = std::time::Instant::now();
        // 每轮刷新「我在等」的标记。进程被杀就停更，别的命令据此判断
        // 「任务在等，但没人接了」——agent 把 ask 丢后台就是这么被发现的。
        store.wait_touch(task_id);

        // 常驻会跑很久，期间任务可能被 agent 在另一个进程里 ask / resume。
        // 每轮回读一次：ask_at 空 = 进行中态，非空 = 提问后等回复。
        // 不回读就会拿着启动时的旧状态，新的提问窗口收不到邮件回信。
        let ask_at = store.ask_at(&claim.task_id);
        let (has_ask, ask_at) = (!ask_at.is_empty(), ask_at);
        let baseline_after = baseline.observe(has_ask, &ask_at, &chrono::Local::now().to_rfc3339());
        let comment_after = if ts_after(&last_comment_ts, &baseline_after) {
            last_comment_ts.clone()
        } else {
            baseline_after
        };

        // 常驻（forever）监听「只认用户回 1」：哪怕任务在别处被 done/close/release，
        // 或被用户在网页手动拖到列4/列5、改状态为 已解决/已完成，也继续轮询等用户回 1。
        // 不主动停——回 1 才是唯一收尾信号，中途任务被动了不该让监听静默结束。
        // 非 forever 的老路径（--once）保留短路：agent 明确只想等一轮外部收尾。
        if !forever {
            // 等待期间任务可能被别处 done/close/release 掉，那就别再等了。
            if let Some(c) = store.get_claim(task_id) {
                if !c.active() {
                    store.wait_drop(task_id);
                    return Ok(WaitOutcome::Gone {
                        stage: c.stage_to.clone(),
                        claim: c,
                        waited_secs: started.elapsed().as_secs(),
                    });
                }
            }

            // 用户在网页手动收尾（改状态为 已解决/已完成，或拖到列4/列5）→ 任务已完成，
            // 标记本地 claim 收尾并停止等待，别再傻等评论。
            // 30 秒查一次就够：这是一次 MCP 往返，每 5 秒查会把邮件轮询一起拖慢。
            if last_external.elapsed().as_secs() >= 30 {
                last_external = std::time::Instant::now();
                if let Some((_, st)) = external_done_state(&mut ctx, &claim.project_id, &claim.task_id) {
                    let stage = if st == "closed" { STAGE_CLOSED } else { STAGE_DONE };
                    let _ = store.set_claim_stage(task_id, stage, "用户手动收尾（改状态/拖到列4-5）");
                    let c = store.get_claim(task_id).unwrap_or_else(|| claim.clone());
                    store.wait_drop(task_id);
                    return Ok(WaitOutcome::Gone {
                        stage: stage.to_string(),
                        claim: c,
                        waited_secs: started.elapsed().as_secs(),
                    });
                }
            }
        }

        // 邮件回信：不等 Teambition 接口，先查信箱。
        // 不管 waiting 还是 running 都听邮件。以前只在 has_ask 时听，agent 干活那段
        // 窗口用户回的邮件就永远没人消费，看着像「后台断了」。
        if crate::mail::can_receive(&ctx.tb.cfg) && last_mail.elapsed().as_secs() >= mail_poll {
            last_mail = std::time::Instant::now();
            let imap_started = std::time::Instant::now();
            let marker = format!("[TB {}]", claim.task_id);
            match imap.poll(&marker) {
                Ok(msgs) => {
                    // 自己发出的澄清信偶尔会回到 INBOX：跳过，别当成用户回复。
                    let mails: Vec<String> = msgs
                        .into_iter()
                        .filter(|m| !m.trim_start().starts_with("没识别到你的选择"))
                        .collect();
                    for m in &mails {
                        // 先落盘：会话还没被唤起、监听被重启，原话也还在。
                        let tag = parse_reply(&format!("（邮件回复）\n\n{m}")).0.event_tag();
                        crate::events::append(&store.root, task_id, "mail", m, &tag);
                    }
                    // 收到邮件回信：无论待回复/执行中，都写唤醒握手文件，让 dsh-tba-bridge
                    // 注入会话立刻唤醒。收尾仍由 action==Closed 走 finish 决定，互不干扰。
                    if let Some(last) = mails.last() {
                        let tag = parse_reply(&format!("（邮件回复）\n\n{last}")).0.event_tag();
                        write_wake_request(&store.root, task_id, &format!("（邮件回复）\\n\\n{last}"), &tag);
                    }
                    if has_ask && !mails.is_empty() {
                        // ① 留痕：用户还是能在 Teambition 动态里看到自己回过什么。
                        for m in &mails {
                            let body = format!("（邮件回复）\n\n{m}");
                            if let Err(e) = ctx.post_comment(&claim.task_id, &body) {
                                eprintln!("邮件回信写入任务评论失败: {e}");
                            }
                        }
                        // ② **直接流转**，不再绕「写评论 → 下一轮读评论 → resume」。
                        // 评论接口有可见性延迟时，旧路径会白等好几个循环，实测从
                        // 邮件进 INBOX 到被捞起/处理要 30 秒以上。用户原话直接合成
                        // CommentInfo 交给 agent，评论只当留痕、不再是必经之路。
                        let last = mails.last().cloned().unwrap_or_default();
                        let (action, body) = parse_reply(&format!("（邮件回复）\n\n{last}"));
                        let replies: Vec<CommentInfo> = mails
                            .iter()
                            .map(|m| CommentInfo {
                                id: String::new(),
                                author: "邮件".to_string(),
                                created: chrono::Local::now().to_rfc3339(),
                                text: format!("（邮件回复）\n\n{m}"),
                            })
                            .collect();
                        match resume(store, task_id) {
                            Ok((c, _)) => {
                                let claim = if action == ReplyAction::Closed {
                                    finalize_on_close(store, task_id);
                                    close_claim(store, task_id)?
                                } else {
                                    c
                                };
                                let outcome = WaitOutcome::Replied {
                                    claim,
                                    replies,
                                    action,
                                    body,
                                    waited_secs: started.elapsed().as_secs(),
                                };
                                if emit(&outcome) {
                                    store.wait_drop(task_id);
                                    return Ok(outcome);
                                }
                                // 常驻监听继续跑。留痕评论是 tba 自己写的，下面过滤掉，
                                // 别把它当成用户新发言再唤醒一次。
                                last_comment_ts = chrono::Local::now().to_rfc3339();
                                continue;
                            }
                            Err(e) => {
                                // 评论已经写过了，让下面「读评论 → resume」那条老路兜底，
                                // 别因为一次网络抖动把用户的回复吞掉。
                                eprintln!("邮件回复直接流转失败（评论通道兜底）: {e}");
                            }
                        }
                    } else if !mails.is_empty() {
                        // 执行中态不往评论里写（那是用户的回复通道，会污染下一次 ask
                        // 的时间基准），只交给 agent 看。
                        for m in &mails {
                            noted.push(format!("（邮件回复）\n\n{m}"));
                        }
                        // 收到邮件回信：写唤醒握手，让 dsh-tba-bridge 注入会话。
                        if let Some(last) = mails.last() {
                            let tag = parse_reply(&format!("（邮件回复）\n\n{last}")).0.event_tag();
                            write_wake_request(&store.root, task_id, &format!("（邮件回复）\n\n{last}"), &tag);
                        }
                    }
                }
                Err(e) => eprintln!("IMAP 收信失败（评论轮询照常）: {e}"),
            }
            let spent = imap_started.elapsed();
            if spent.as_secs() >= 2 {
                eprintln!("… IMAP 轮询耗时 {:.1}s", spent.as_secs_f64());
            }
        }

        // 只看「监听基准之后」的评论。waiting 用 ask_at（提问时刻），
        // running 用本次监听启动时刻。以前 running 干脆不读评论，那段窗口的
        // 回复全丢了——这正是「执行中也能后台更新」要补的洞。
        // 独立节流：评论 MCP 往返 10 秒一次，不跟邮件挤同一轮，避免拖慢邮件。
        // 节流轮 fresh 为空，后续水位/唤醒逻辑天然跳过，下次读按 created 补回。
        let fresh: Vec<CommentInfo> = if last_comment_poll.elapsed().as_secs() >= COMMENT_POLL_SECS {
            last_comment_poll = std::time::Instant::now();
            ctx.read_comments(&claim.task_id)
                .unwrap_or_default()
                .into_iter()
                .filter(|c| ts_after(&c.created, &comment_after))
                // 邮件回信由 tba 自己写进评论留痕，不是用户新发言，别重复唤醒。
                .filter(|c| !c.text.trim_start().starts_with("（邮件回复）"))
                .collect()
        } else {
            Vec::new()
        };
        // 常驻监听不退出，水位推到本轮最新一条，下一轮才不会把同一批评论重放。
        if let Some(mx) = fresh.iter().map(|c| c.created.as_str()).max() {
            if ts_after(mx, &last_comment_ts) {
                last_comment_ts = mx.to_string();
            }
        }
        if !fresh.is_empty() {
            // 收到评论：先写唤醒握手文件（dsh-tba-bridge 插件会据此注入会话）。
            // 以最后一条为准——用户可能先打错再改口。
            let last_text = fresh
                .last()
                .map(|c| c.text.clone())
                .unwrap_or_default();
            let tag = parse_reply(&last_text).0.event_tag();
            write_wake_request(&store.root, task_id, &last_text, &tag);
        }
        if !fresh.is_empty() && !has_ask {
            // 执行中态：不 resume、不改状态、不碰看板列，只记录 + 退出唤醒会话。
            // 状态流转仍由 agent 看完原话后自己决定，避免跟它手上的活打架。
            for c in &fresh {
                let tag = parse_reply(&c.text).0.event_tag();
                crate::events::append(&store.root, task_id, "comment", &c.text, &tag);
                noted.push(c.text.clone());
            }
        } else if !fresh.is_empty() {
            // 按**最后一条**回复判动作：用户可能先打错再改口，以最后一条为准。
            let last = fresh
                .last()
                .map(|c| c.text.clone())
                .unwrap_or_default();
            let (action, body) = parse_reply(&last);
            // 复用 resume：推回 进行中 + 列2，并清掉 ask_at 防止下次读重。
            // 任务已被外部收尾时 resume 会报错——但 forever 监听只认用户回 1，
            // 不该因此崩掉：本地把 claim 拉回 running 继续听，等用户回 1 再收尾。
            let (c, replies) = match resume(store, task_id) {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("… 回复到达时任务已被外部收尾（{e}），继续监听等用户回 1");
                    let _ = store.set_claim_stage(task_id, STAGE_DOING, "");
                    let _ = store.clear_ask_at(&claim.task_id);
                    (store.get_claim(task_id).unwrap_or_else(|| claim.clone()), Vec::new())
                }
            };
            // 回复 1 = 用户明确授权收尾 → tb 直接执行。
            // （agent 自己跑 tb done 依然禁止，这里执行的是**用户**的指令。）
            let claim2 = if action == ReplyAction::Closed {
                let _ = finalize_on_close(store, task_id);
                close_claim(store, task_id).unwrap_or_else(|e| {
                    eprintln!("… 收尾时任务已是终态（{e}），沿用当前 claim");
                    store.get_claim(task_id).unwrap_or(c.clone())
                })
            } else {
                c
            };
            let outcome = WaitOutcome::Replied {
                claim: claim2,
                replies,
                action,
                body,
                waited_secs: started.elapsed().as_secs(),
            };
            if emit(&outcome) {
                store.wait_drop(task_id);
                return Ok(outcome);
            }
            // 常驻监听继续：resume 已把任务推回进行中，下一轮按执行中态接着听。
            continue;
        }

        // 执行中收到的（邮件 + 评论）一起交出去。
        if !noted.is_empty() {
            // 执行中态也认「1」：用户发 1 就是收尾，常驻监听到此为止。
            let closing = noted
                .iter()
                .rev()
                .any(|t| parse_reply(t).0 == ReplyAction::Closed);
            let outcome = WaitOutcome::Noted {
                claim: claim.clone(),
                replies: std::mem::take(&mut noted),
                waited_secs: started.elapsed().as_secs(),
            };
            let stop = emit(&outcome);
            if closing {
                let _ = finalize_on_close(store, task_id);
                let c = close_claim(store, task_id).unwrap_or_else(|e| {
                    eprintln!("… 收尾时任务已是终态（{e}），沿用当前 claim");
                    store.get_claim(task_id).unwrap_or(claim.clone())
                });
                let done = WaitOutcome::Replied {
                    claim: c,
                    replies: Vec::new(),
                    action: ReplyAction::Closed,
                    body: String::new(),
                    waited_secs: started.elapsed().as_secs(),
                };
                emit(&done);
                store.wait_drop(task_id);
                return Ok(done);
            }
            if stop {
                store.wait_drop(task_id);
                return Ok(outcome);
            }
            // 常驻监听继续，不改状态、不碰看板列。
            continue;
        }

        // 边等边续命：running 的 claim 靠这里保活，避免被 sweep 误判会话断开。
        // 常驻监听自己就是「会话还活着」的证据，不用 agent 再手动 beat。
        // 心跳超时阈值 300 秒，60 秒刷一次绰绰有余，省下每轮一次 MCP 往返。
        if last_beat.elapsed().as_secs() >= 60 {
            last_beat = std::time::Instant::now();
            let _ = beat(store, task_id);
        }

        let waited = started.elapsed().as_secs();
        // 慢轮诊断：主循环被拖长时，邮件轮询的实际间隔也跟着变长。打出来别再靠猜。
        let loop_secs = loop_started.elapsed().as_secs();
        if loop_secs >= 12 {
            eprintln!("… 本轮循环耗时 {loop_secs}s（邮件轮询间隔会被同步拉长）");
        }
        // 常驻模式永不因超时退出。以前每 540 秒 exit(2) 要 agent 手动重跑 wait，
        // agent 那一轮回复一结束就没人续，监听就真的断了。
        if !forever && waited >= timeout {
            let c = store.get_claim(task_id).unwrap_or_else(|| claim.clone());
            return Ok(WaitOutcome::Timeout {
                claim: c,
                waited_secs: waited,
            });
        }
        // 进度走 stderr，不污染 stdout（agent 读的是 stdout 正文）。常驻会跑几小时，
        // 5 分钟一条就够，别把日志刷爆。
        if waited >= next_report {
            eprintln!("… 常驻监听中，已等 {waited} 秒（每 {interval} 秒查一次，收到回复才退出）");
            next_report = waited + 300;
        }
        let step = if forever {
            interval
        } else {
            interval.min(timeout - waited).max(1)
        };
        std::thread::sleep(std::time::Duration::from_secs(step));
    }
}

// 心跳写入已停用（保留签名给旧调用方）：只回读 claim，不再刷新 heartbeat_at。
pub fn beat(store: &Store, claim_id: &str) -> Result<Claim, String> {
    store.get_claim(claim_id).ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))
}

// 退回队列：未完成 + 列1。agent 主动放弃，或会话断开时由 sweep 调用。
// note 只放简报/报告，退回原因不写备注——状态和列已经表达了。
fn revert_to_queue(ctx: &mut Ctx, claim: &Claim) -> Result<(), String> {
    let stages = ctx.ensure_stages(&claim.project_id)?;
    let todo = ctx
        .find_stage(&stages, STAGE_TODO)
        .ok_or("缺少「未完成」阶段")?
        .clone();
    let cur = ctx
        .task_info(&claim.task_id)
        .map(|t| t.stage_id)
        .unwrap_or_default();
    ctx.move_task_if_changed(&claim.task_id, &cur, &todo)?;
    let _ = ctx.move_to_list(
        &claim.task_id,
        &claim.project_id,
        &ctx.tb.cfg.tasklist_queue.clone(),
    );
    Ok(())
}

// 主动放弃：未完成 + 列1。
pub fn release(store: &Store, claim_id: &str, reason: &str) -> Result<Claim, String> {
    let claim = store
        .get_claim(claim_id)
        .ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))?;
    if !claim.active() {
        return Err(format!(
            "任务当前阶段是 {}，不是活动状态",
            claim.stage_to
        ));
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    revert_to_queue(&mut ctx, &claim)?;
    store.set_claim_stage(claim_id, STAGE_TODO, reason)?;
    store
        .get_claim(claim_id)
        .ok_or_else(|| format!("找不到对应任务。用 `tba task list` 查 task_id"))
}

// 心跳超时回收已停用：保留签名与空返回，调用方无需改；不再回滚 running 任务。
// 外部已收尾任务的识别仍由 reap_external_done 负责。
pub fn sweep(_store: &Store, _force: bool) -> Result<Vec<String>, String> {
    Ok(Vec::new())
}
// 唯一性策略（用户 2026-10-26 定）：Teambition 没有「每类型只有一个任务」的约束，
// task.create 也没有幂等键，所以**不追求「绝不重复」，只做三层兜底**：
//   ① 查的时候按 sfc 筛出全部候选，取「备注最长」的那个（内容最多 = 真正在用的）；
//   ② 建的时候用本地文件锁包住「查→建」，挡住同机并发；
//   ③ 发现多条不自动删，只告警列 id，让人手动归档。

// ---- 项目记忆：分片 + 富文本字段 ----
//
// 为什么分片：Teambition 的 RTF 自定义字段单值上限 **9999 字符**（实测写 12000
// 会被服务端截断到 9999），一份记忆装不下。所以按「节」拆成多个任务：
//   项目记忆 1 · 红线 / 2 · 决策 / 3 · 踩坑
// 读取时按序号拼接，写入时只碰对应那一片，天然避开并发覆盖。
//
// 为什么不用任务备注：`task.update` 的 `note` 参数实测会落到 `content`（标题）上，
// 备注在建完任务之后就改不动了。为什么不用 `customfield-rtf-update`：它把内容
// 截断到 100 字符。写入必须走 `customfield-update` + jsonValue。详见 tb记忆设计.md。

// ---- 项目记忆：一条记忆 = 一条状态为 mem 的普通任务，正文在备注 ----
//
// 为什么是「一条记忆一条任务」而不是固定几个分片：备注是内置字段、单条能装
// 5000+ 字，一条记忆本来就只该是几十到几百字的结论，用不着分片。而
// 「每加一条记忆就加一条任务」让写入变成纯 append（不读旧内容、不改旧任务），
// 两个 agent 同时写也不会互相覆盖。
// 代价是任务数会增长，所以读取时按节分组拼成 markdown，--status 负责告警条数。
#[derive(Clone)]
pub struct MemoryEntry {
    pub task_id: String,
    // 节名（红线/决策/踩坑），从标题解析
    pub section: String,
    // 备注正文
    pub text: String,
    pub created: String,
}

#[derive(Clone)]
pub struct ProjectMemory {
    pub entries: Vec<MemoryEntry>,
    // 按节分组的完整 markdown
    pub text: String,
}

// 记忆任务标题：`{节名} · {正文首行摘要}`
//
// 标题是节名的唯一来源（没有别的字段可挂），所以必须**以节名开头**。
// 摘要只是为了在网页看板上一眼看出这条是什么。
pub fn memory_title(section: &str, text: &str) -> String {
    let first = text
        .lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let brief: String = first.chars().take(MEMORY_TITLE_BRIEF).collect();
    let brief = brief.trim_end_matches(['.', '。', ',', '，', ';', '；', ':', '：']);
    if brief.is_empty() {
        section.to_string()
    } else {
        format!("{section}{MEMORY_TITLE_SEP}{brief}")
    }
}

// 从标题解析节名。认不出返回 None——宁可当成「不是记忆任务」，
// 也不要把用户的普通任务误当记忆读进来。
//
// 只认「标题就是节名」或「标题以 节名+分隔符 开头」，这样用户手动改摘要
// （分隔符后面那段）不会让识别失效。
pub fn parse_memory_title(title: &str) -> Option<String> {
    let t = title.trim();
    for sec in MEMORY_SECTIONS {
        if t == sec {
            return Some(sec.to_string());
        }
        if let Some(rest) = t.strip_prefix(sec) {
            if rest.starts_with(MEMORY_TITLE_SEP)
                || rest.starts_with('：')
                || rest.starts_with(':')
            {
                return Some(sec.to_string());
            }
        }
    }
    None
}

// 批量读任务的备注：**一批一次请求**，别一个任务一次请求。
//
// 必须走 `teambition.task.query` + fields（taskId 支持逗号分隔）：
// `project.task-query`（列表）不保证返回 note，拿它当正文会退化成标题。
pub(crate) fn read_task_notes(
    ctx: &mut Ctx,
    ids: &[String],
) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    if ids.is_empty() {
        return Ok(out);
    }
    let tool = ctx.need("get_task", &ctx.map.get_task)?;
    for chunk in ids.chunks(30) {
        let res = ctx.tb.call(
            &tool,
            json!({
                "taskId": chunk.join(","),
                "fields": ["taskId", "content", "note"]
            }),
        )?;
        for item in extract_list(&res, 3) {
            let id = get_str(&item, &["taskId", "id", "_id"]).unwrap_or_default();
            if id.is_empty() {
                continue;
            }
            let note = get_str(&item, &["note", "description", "body", "remark", "detail"])
                .unwrap_or_default();
            out.push((id, note));
        }
    }
    Ok(out)
}

// 列出一个项目的全部记忆条目（状态 = mem 的任务），按创建时间排序。
//
// 只认「标题能解析出节名」的任务：状态 mem 下的其它任务（用户手建的）
// 不当记忆读，避免把无关内容混进记忆。
pub fn list_memory_entries(store: &Store, project_id: &str) -> Result<Vec<MemoryEntry>, String> {
    let mut ctx = Ctx::new(store.clone(), false)?;
    let state_name = store.load_tb_memory(project_id).state().to_string();
    let state = match ctx.find_state(project_id, &state_name)? {
        Some(s) => s,
        // 状态还没建 = 一条记忆都没有。不报错：--status 要能正常显示。
        None => return Ok(Vec::new()),
    };
    let tasks = ctx.list_tasks(project_id, &state)?;
    let mut cands: Vec<(String, String, String)> = Vec::new(); // (id, title, created)
    for t in tasks {
        if parse_memory_title(&t.title).is_none() {
            continue;
        }
        cands.push((t.id, t.title, t.created));
    }
    if cands.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = cands.iter().map(|(id, _, _)| id.clone()).collect();
    let notes = read_task_notes(&mut ctx, &ids)?;
    let mut out: Vec<MemoryEntry> = Vec::new();
    for (id, title, created) in cands {
        let section = match parse_memory_title(&title) {
            Some(s) => s,
            None => continue,
        };
        let text = notes
            .iter()
            .find(|(tid, _)| tid == &id)
            .map(|(_, n)| n.clone())
            .unwrap_or_default();
        out.push(MemoryEntry {
            task_id: id,
            section,
            text,
            created,
        });
    }
    // 按创建时间升序 = 记忆的写入顺序。created 是 ISO 字符串，字典序即时间序。
    out.sort_by(|a, b| a.created.cmp(&b.created));
    Ok(out)
}

// 确保记忆状态存在（幂等）。返回 `名字 (id)`。
//
// 状态由 tb 自动建（taskflow-update 的 tfsJson upsert），新项目开记忆不用去网页。
pub fn ensure_memory_state(store: &Store, project_id: &str) -> Result<String, String> {
    let mut ctx = Ctx::new(store.clone(), false)?;
    let name = store.load_tb_memory(project_id).state().to_string();
    let st = ctx.ensure_state(project_id, &name)?;
    Ok(format!("{} ({})", st.name, st.id))
}

// 读项目记忆。开关关着就报错，**不静默返回空**——
// 静默返回空会让 agent 以为「项目没有记忆」，比报错更危险。
pub fn read_project_memory(store: &Store, project_id: &str) -> Result<ProjectMemory, String> {
    let m = store.load_tb_memory(project_id);
    if !m.enabled {
        return Err(format!(
            "本项目未启用 tba 共享记忆。用 tba memory --on 打开（或 GUI 里的开关）。\n\
             开关文件: {}",
            store
                .project_dir(project_id)
                .join("tb-memory.toml")
                .display()
        ));
    }
    let entries = list_memory_entries(store, project_id)?;
    if entries.is_empty() {
        return Err(format!(
            "本项目还没有记忆。用 tba memory --append \"...\" --section 踩坑 加一条。\n\
             （记忆 = 状态为「{}」的普通任务，正文在备注里；tba memory --init 会把状态建出来）",
            m.state()
        ));
    }
    // 按固定节序输出：红线 → 决策 → 踩坑。每条一行，多行正文缩进续行，
    // 既省 token 又能让 agent 一眼扫完。
    let mut text = String::new();
    for sec in MEMORY_SECTIONS {
        let list: Vec<&MemoryEntry> = entries.iter().filter(|e| e.section == *sec).collect();
        if list.is_empty() {
            continue;
        }
        text.push_str(&format!("## {sec}\n"));
        for e in list {
            let body = e.text.trim();
            if body.is_empty() {
                continue;
            }
            let mut lines = body.lines();
            if let Some(first) = lines.next() {
                text.push_str(&format!("- {}\n", first.trim()));
                for l in lines {
                    if l.trim().is_empty() {
                        continue;
                    }
                    text.push_str(&format!("  {}\n", l.trim_end()));
                }
            }
        }
        text.push('\n');
    }
    Ok(ProjectMemory { entries, text })
}

// 节名校验 + 红线/决策的写权限检查（append 和 overwrite 共用）。
//
// 红线/决策是价值判断，只有用户能改：agent 写这两节必须带 force，
// 否则拒绝——让 agent 自己定规矩，等于没有规矩。
fn check_memory_section<'a>(section: &'a str, force: bool) -> Result<&'a str, String> {
    let sec = if section.is_empty() {
        MEMORY_SECTION_PITFALLS
    } else {
        section
    };
    if !MEMORY_SECTIONS.contains(&sec) {
        return Err(format!(
            "未知分节「{sec}」。可用分节: {}",
            MEMORY_SECTIONS.join(" / ")
        ));
    }
    let guarded = sec == MEMORY_SECTION_RULES || sec == MEMORY_SECTION_DECISIONS;
    if guarded && !force {
        return Err(format!(
            "「{sec}」是价值判断，只有用户能改。确实要写请加 --force。"
        ));
    }
    Ok(sec)
}

// 加一条记忆：**新建一条状态为 mem 的普通任务**，正文写进备注。
//
// 纯 append：不读旧内容、不改旧任务，所以两个 agent 同时写也不会互相覆盖。
// 这就是「每次加记忆都加一条任务」——写入永远不冲突。
pub fn append_memory(
    store: &Store,
    project_id: &str,
    section: &str,
    text: &str,
    force: bool,
) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("要写入的内容是空的".into());
    }
    let sec = check_memory_section(section, force)?;
    let m = store.load_tb_memory(project_id);
    if !m.enabled {
        return Err("本项目未启用 tba 共享记忆。先 tba memory --on".into());
    }
    // 超硬上限必须拒绝，不能静默截断——截断后 agent 以为写进去了，
    // 实际后半段丢了，这是最难查的一类 bug。
    let n = text.chars().count();
    if n > MEMORY_HARD_LIMIT_CHARS {
        return Err(format!(
            "这条记忆 {n} 字，超过单条上限 {MEMORY_HARD_LIMIT_CHARS}。\n\
             一条记忆该是结论不是长文——拆成几条分别 --append。"
        ));
    }
    let mut ctx = Ctx::new(store.clone(), false)?;
    let state = ctx.ensure_state(project_id, m.state())?;
    let title = memory_title(sec, text);
    let id = ctx.create_marked_task(project_id, &title, text, &state)?;
    // 记忆任务统一落「记忆」列；列缺失只告警，不阻断写入。
    let memory_list = ctx.tb.cfg.tasklist_memory.clone();
    let list_ok = ctx.move_to_list(&id, project_id, &memory_list).unwrap_or(false);
    // 数一下该节现在多少条，超上限就在返回值里告警（不阻断）。
    let count = list_memory_entries(store, project_id)?
        .iter()
        .filter(|e| e.section == sec)
        .count();
    let mut msg = format!(
        "已加一条「{sec}」记忆（任务 {}，{n} 字）。该节现在 {count} 条。",
        &id[..id.len().min(12)]
    );
    msg.push_str("\n判定标准：下一个 agent 不知道这条，会不会做错事？");
    if !list_ok {
        msg.push_str(&format!("\n⚠️ 任务 {id} 没能挪到「{memory_list}」列，请手动拖。"));
    }
    if n > MEMORY_SOFT_LIMIT_CHARS {
        msg.push_str(&format!(
            "\n⚠️ 这条 {n} 字，超过软上限 {MEMORY_SOFT_LIMIT_CHARS}，该拆短了。"
        ));
    }
    if count > MEMORY_SECTION_LIMIT {
        msg.push_str(&format!(
            "\n⚠️「{sec}」已 {count} 条，超过上限 {MEMORY_SECTION_LIMIT}，该合并淘汰了。"
        ));
    }
    Ok(msg)
}

// 覆盖某一节：把这节的旧任务**归档**（进回收站、可恢复），再写一条新的。
//
// 为什么归档而不是删：Teambition 删任务不可逆，归档还能捞回来。
pub fn overwrite_memory(
    store: &Store,
    project_id: &str,
    section: &str,
    text: &str,
    force: bool,
) -> Result<String, String> {
    if !force {
        return Err("整节覆盖会把这一节的旧记忆全部归档，必须加 --force".into());
    }
    let sec = check_memory_section(section, true)?;
    let old: Vec<String> = list_memory_entries(store, project_id)?
        .into_iter()
        .filter(|e| e.section == sec)
        .map(|e| e.task_id)
        .collect();
    let mut archived = 0usize;
    if !old.is_empty() {
        let mut ctx = Ctx::new(store.clone(), false)?;
        if let Some(tool) = ctx.find_tool("teambition.task.archive") {
            for id in &old {
                ctx.tb.call(&tool, json!({ "taskId": id }))?;
                archived += 1;
            }
        } else {
            return Err(
                "MCP 工具集里找不到归档工具（task.archive），覆盖会留下旧条目，已中止".into(),
            );
        }
    }
    let msg = append_memory(store, project_id, sec, text, true)?;
    Ok(format!(
        "已覆盖「{sec}」：归档旧任务 {archived} 条，写入新的一条。\n{msg}"
    ))
}

// 项目记忆状态摘要（给 tb memory --status 和 GUI 用）。
pub fn project_memory_status(store: &Store, project_id: &str) -> Result<String, String> {
    let saved = store.load_tb_memory(project_id);
    let mut s = String::new();
    s.push_str(&format!(
        "开关: {}\n记忆状态: {}\n",
        if saved.enabled { "开" } else { "关" },
        saved.state()
    ));
    // 状态检查放在开关判断之前：开关关着也要能看出「状态还没建」，
    // 否则用户开了开关才发现跑不起来。
    let mut ctx = Ctx::new(store.clone(), false)?;
    let state = ctx.find_state(project_id, saved.state())?;
    match &state {
        Some(st) => s.push_str(&format!("状态 id: {}\n", &st.id[..st.id.len().min(12)])),
        None => {
            s.push_str("状态: ❌ 还没建（tba memory --init 会自动建）\n");
            return Ok(s);
        }
    }
    if !saved.enabled {
        s.push_str("（关着的时候 tba memory 不读云端记忆）\n");
        return Ok(s);
    }
    drop(ctx);
    let entries = list_memory_entries(store, project_id)?;
    if entries.is_empty() {
        s.push_str("记忆: 还没有。tba memory --append \"...\" 加一条。\n");
        return Ok(s);
    }
    s.push_str("分节:\n");
    let mut total = 0usize;
    for sec in MEMORY_SECTIONS {
        let list: Vec<&MemoryEntry> = entries.iter().filter(|e| e.section == *sec).collect();
        let chars: usize = list.iter().map(|e| e.text.chars().count()).sum();
        total += chars;
        let warn = if list.len() > MEMORY_SECTION_LIMIT {
            format!(" ⚠️ 超过 {} 条，该合并了", MEMORY_SECTION_LIMIT)
        } else {
            String::new()
        };
        s.push_str(&format!("  {sec}: {} 条 / {chars} 字{warn}\n", list.len()));
    }
    s.push_str(&format!(
        "合计 {} 条 / {total} 字（单条上限 {MEMORY_HARD_LIMIT_CHARS}）\n",
        entries.len()
    ));
    Ok(s)
}

// 把旧的本地记忆目录（data/projects/<id>/memory/）迁成「踩坑」记忆。
//
// 一个本地文件 = 一条记忆任务，正文前标一句来源。
// **不删本地**——迁移是单向的，本地留作备份。真要清理由用户自己动手。
pub fn import_local_memory(store: &Store, project_id: &str) -> Result<String, String> {
    let files = store.read_memory(project_id);
    if files.is_empty() {
        return Ok(format!(
            "本地记忆目录是空的，没什么可迁的。目录: {}",
            store.memory_dir(project_id).display()
        ));
    }
    let stamp = chrono::Local::now().format("%Y-%m-%d");
    let mut added = 0usize;
    let mut chars = 0usize;
    for (name, content) in &files {
        let body = content.trim();
        if body.is_empty() {
            continue;
        }
        chars += body.chars().count();
        let text = format!("迁移自 {name}（{stamp}）：\n{body}");
        append_memory(store, project_id, MEMORY_SECTION_PITFALLS, &text, false)?;
        added += 1;
    }
    Ok(format!(
        "已把 {added} 个本地文件（{chars} 字）迁成 {added} 条「{MEMORY_SECTION_PITFALLS}」记忆。\n\
         本地文件保留未删。"
    ))
}

// ---- skill ----
#[derive(Clone)]
pub struct SkillItem {
    pub task_id: String,
    pub name: String,
    pub content: String,
    pub on: bool,
}

pub fn list_skills(store: &Store, project_id: &str) -> Result<Vec<SkillItem>, String> {
    let mut ctx = Ctx::new(store.clone(), false)?;
    // skill = 状态为 skill 的普通任务（不是任务类型、不限看板列）。
    let state = match ctx.find_state(project_id, SKILL_STATE)? {
        Some(s) => s,
        None => {
            // 云端明确「没有 skill 状态」= 这个项目就是没有 skill，缓存也清空，
            // 免得缓存里还留着一批早就不存在的能力。
            save_skills_cache(store, project_id, &[]);
            return Ok(Vec::new());
        }
    };
    let tasks = ctx.list_tasks(project_id, &state)?;
    if tasks.is_empty() {
        return Ok(Vec::new());
    }
    // 正文在备注里，批量读一次（列表接口不保证带 note）。
    let ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
    let notes = read_task_notes(&mut ctx, &ids)?;
    let switches = store.load_switches();
    let sw = switches.get(project_id).cloned().unwrap_or_default();
    let mut out: Vec<SkillItem> = tasks
        .into_iter()
        .map(|t| {
            let on = sw.get(&t.title).cloned().unwrap_or(false);
            let content = notes
                .iter()
                .find(|(id, _)| id == &t.id)
                .map(|(_, n)| n.clone())
                .unwrap_or_default();
            SkillItem {
                task_id: t.id,
                name: t.title,
                content,
                on,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    // 顺手落一份本地缓存，供本地展示用。
    // 写失败不影响正常流程——缓存只是辅助数据。
    save_skills_cache(store, project_id, &out);
    Ok(out)
}

/// 项目能力的本地缓存：data/projects/<id>/skills.json。
///
/// 为什么缓存 skill：能力本质是一段提示词，勾选和拼装都在本地完成，只有「存哪儿」
/// 依赖 Teambition。缓存供本地快速展开项目、勾选能力、复制开工文案。
pub fn save_skills_cache(store: &Store, project_id: &str, items: &[SkillItem]) {
    let arr: Vec<serde_json::Value> = items
        .iter()
        .map(|s| {
            json!({
                "task_id": s.task_id,
                "name": s.name,
                "content": s.content,
                "on": s.on,
            })
        })
        .collect();
    let p = skills_cache_path(store, project_id);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(s) = serde_json::to_string_pretty(&arr) {
        let _ = std::fs::write(p, s);
    }
}

/// 读能力缓存。没有缓存返回空 vec（这个项目还没同步过）。
pub fn cached_skills(store: &Store, project_id: &str) -> Vec<SkillItem> {
    let Ok(s) = std::fs::read_to_string(skills_cache_path(store, project_id)) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Vec<serde_json::Value>>(&s) else {
        return Vec::new();
    };
    let mut out: Vec<SkillItem> = v
        .iter()
        .map(|x| SkillItem {
            task_id: x["task_id"].as_str().unwrap_or_default().to_string(),
            name: x["name"].as_str().unwrap_or_default().to_string(),
            content: x["content"].as_str().unwrap_or_default().to_string(),
            on: x["on"].as_bool().unwrap_or(false),
        })
        .filter(|s| !s.name.trim().is_empty())
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn skills_cache_path(store: &Store, project_id: &str) -> std::path::PathBuf {
    store.project_dir(project_id).join("skills.json")
}

pub fn push_skill(
    store: &Store,
    project_id: &str,
    name: &str,
    content: &str,
) -> Result<String, String> {
    let mut ctx = Ctx::new(store.clone(), false)?;
    let state = ctx.ensure_state(project_id, SKILL_STATE)?;
    // 同名 skill 已存在则更新：标题 = 名字，正文 = 备注（两次调用，各管一个字段）。
    let tasks = ctx.list_tasks(project_id, &state)?;
    let memory_list = ctx.tb.cfg.tasklist_memory.clone();
    if let Some(exist) = tasks.iter().find(|t| t.title == name) {
        ctx.update_task_content(&exist.id, name, content)?;
        let ok = ctx.move_to_list(&exist.id, project_id, &memory_list).unwrap_or(false);
        let mut out = format!("已更新 skill: {name} ({})", exist.id);
        if !ok { out.push_str(&format!("；⚠️ 没能挪到「{memory_list}」列，请手动拖。")); }
        return Ok(out);
    }
    // 新建：普通 Task + 状态 skill，正文写备注。
    // 不占「未完成」，所以 claim 永远领不到它（claim 只查未完成）。
    let id = ctx.create_marked_task(project_id, name, content, &state)?;
    let ok = ctx.move_to_list(&id, project_id, &memory_list).unwrap_or(false);
    let mut out = format!("已创建 skill: {name} ({id})");
    if !ok { out.push_str(&format!("；⚠️ 没能挪到「{memory_list}」列，请手动拖。")); }
    Ok(out)
}

// ---- 内置能力模板 ----
//
// 正文统一放在 caps 模块：那是**本地、跨项目**的通用能力库，GUI 里能增删改查，
// 换项目也还在。这里保留的只是「把某条能力推成项目 skill」的老入口——项目 skill
// 存在 Teambition 云端、按项目隔离，只在该项目确实要把某条流程钉在云端时才用。
pub const SKILL_SHOT: &str = crate::caps::BODY_SHOT;
pub const SKILL_GIT: &str = crate::caps::BODY_GIT;
pub const SKILL_RELEASE_TBA: &str = crate::caps::BODY_RELEASE;
pub const SKILL_GUI: &str = crate::caps::BODY_GUI;

// (名字, 一句话说明, 正文)。说明给 `tba skill-tpl` 用，agent 先看目录再决定推哪个。
pub const BUILTIN_SKILLS: &[(&str, &str, &str)] = &[
    ("shot", "截图：一条命令出 png，后台窗口也能截", SKILL_SHOT),
    ("git-main", "提交并推送（GitButler 项目自动走 but）", SKILL_GIT),
    (
        "release",
        "发版：生成 workflow / 打 tag / 等 CI / 列产物",
        SKILL_RELEASE_TBA,
    ),
    (
        "gui-notes",
        "写 GUI 的注意事项：黑体、字体可选、别出豆腐块",
        SKILL_GUI,
    ),
    // 老名字，保留给已经推过 release-push 的项目（同名覆盖成新版内容）
    ("release-push", "老名字，等同 release", SKILL_RELEASE_TBA),
];

// 把内置模板推成项目 skill。同名会覆盖旧正文（push_skill 的行为）。
pub fn init_builtin_skills(
    store: &Store,
    project_id: &str,
    only: Option<&str>,
) -> Result<String, String> {
    let mut out: Vec<String> = Vec::new();
    for (name, _, body) in BUILTIN_SKILLS {
        match only {
            Some(o) => {
                if o != *name {
                    continue;
                }
            }
            // 老名字不进默认批量推送：新项目里出现两条同内容的 skill 纯属噪音，
            // 只有点名要它（--name release-push）时才推。
            None => {
                if *name == "release-push" {
                    continue;
                }
            }
        }
        out.push(push_skill(store, project_id, name, body)?);
    }
    if out.is_empty() {
        return Err(format!(
            "没有这个内置 skill: {}（可选 {}）",
            only.unwrap_or(""),
            BUILTIN_SKILLS
                .iter()
                .map(|(n, _, _)| *n)
                .collect::<Vec<_>>()
                .join(" / ")
        ));
    }
    Ok(out.join("\n"))
}

// 删除 skill：归档那条任务。Teambition 没有硬删除，归档就是不显示。
pub fn archive_skill(store: &Store, project_id: &str, name: &str) -> Result<String, String> {
    let mut ctx = Ctx::new(store.clone(), false)?;
    let Some(state) = ctx.find_state(project_id, SKILL_STATE)? else {
        return Err("项目还没有 skill 状态".to_string());
    };
    let tasks = ctx.list_tasks(project_id, &state)?;
    let Some(t) = tasks.iter().find(|t| t.title == name) else {
        return Err(format!("没找到 skill: {name}"));
    };
    let tool = ctx
        .find_tool("teambition.task.archive")
        .ok_or("MCP 工具集里找不到归档工具（task.archive）")?;
    ctx.tb.call(&tool, json!({ "taskId": t.id }))?;
    Ok(format!("已删除 skill: {name}"))
}

// ---- 导出：把项目 skill / mem 拉成本地两个 md ----
//
// 目的：让人在本地直接看到「agent 读到的 skill / mem 到底长什么样」，
// 而不用去网页一条条点任务。每次调用都重新从 Teambition 拉一遍，
// 所以「下载」和「刷新」是同一个动作。
//
//   data/projects/<id>/skillmem/skill.md  所有 skill 正文合并（标出启用状态）
//   data/projects/<id>/skillmem/mem.md    按节分组的记忆（= tb memory 的输出）
pub struct SkillMemExport {
    pub dir: std::path::PathBuf,
    pub skill_file: std::path::PathBuf,
    pub mem_file: std::path::PathBuf,
    pub skill_count: usize,
    pub skill_on: usize,
    pub mem_count: usize,
    pub mem_chars: usize,
}

pub fn export_skill_mem(
    store: &Store,
    project_id: &str,
    project_name: &str,
) -> Result<SkillMemExport, String> {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
    let skills = list_skills(store, project_id)?;
    let skill_on = skills.iter().filter(|s| s.on).count();

    // 文件结构：**正文在前、说明在后**。
    // agent 其实不读这个文件——它跑 `tba skill <名字>` / `tba memory` 读云端，
    // stdout 就是这里的正文部分。把项目名/时间放头部会让人误以为 agent 也看到那些。
    let mut s = String::new();
    if skills.is_empty() {
        s.push_str("（本项目还没有 skill。用 `tba skill-push` 加一条。）\n\n");
    }
    for it in &skills {
        // 段头是 tb 加的边界行（agent 读单个 skill 时没有它），
        // 但没有它多个 skill 的正文会连成一片，只能留着。
        s.push_str(&format!(
            "## {}{}\n\n",
            it.name,
            if it.on { "" } else { "（未启用）" }
        ));
        let body = it.content.trim();
        if body.is_empty() {
            s.push_str("（正文为空）\n\n");
        } else {
            s.push_str(body);
            s.push_str("\n\n");
        }
    }
    s.push_str(&format!(
        "---\n\n\
         # 说明（agent 读不到这段）\n\n\
         - 项目: {project_name} `{project_id}`\n\
         - 拉取时间: {stamp}\n\
         - 共 {} 个 skill（启用 {} 个）\n\
         - agent 执行 `tba skill <名字> --project <id>`，stdout 就是该名字下面那段正文；\
         上面每段的 `## 名字` 是 tb 加的分隔行，agent 读不到\n\
         - 开工文案里只列**已启用**的名字，正文按需读\n",
        skills.len(),
        skill_on
    ));

    // 记忆：开关关着 / 一条没有时，read_project_memory 会报错并说清原因，
    // 这里把原因写进文件而不是让整次导出失败——「看不了 skill」也得能看。
    let (mem_count, mem_chars, mem_body) = match read_project_memory(store, project_id) {
        Ok(pm) => (pm.entries.len(), pm.text.chars().count(), pm.text),
        Err(e) => (
            0usize,
            0usize,
            format!("（没读到记忆：agent 跑 tba memory 会直接报错，原因如下）\n\n{e}\n"),
        ),
    };
    let mut m = mem_body.trim_end().to_string();
    m.push_str(&format!(
        "\n\n---\n\n\
         # 说明（agent 读不到这段）\n\n\
         - 项目: {project_name} `{project_id}`\n\
         - 拉取时间: {stamp}\n\
         - 共 {mem_count} 条 / {mem_chars} 字\n\
         - agent 执行 `tba memory --project <id>`，stdout 就是上面「---」之前的全部内容\
         （按节分组，一条一行，多行正文缩进续行）\n"
    ));

    let dir = store.skillmem_dir(project_id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("建目录 {} 失败: {e}", dir.display()))?;
    let skill_file = dir.join("skill.md");
    let mem_file = dir.join("mem.md");
    write_text_atomic(&skill_file, &s)?;
    write_text_atomic(&mem_file, &m)?;
    Ok(SkillMemExport {
        dir,
        skill_file,
        mem_file,
        skill_count: skills.len(),
        skill_on,
        mem_count,
        mem_chars,
    })
}

// 先写临时文件再 rename：导出文件可能正被编辑器/agent 读着，
// 直接覆盖会让对方读到写了一半的内容。
fn write_text_atomic(path: &std::path::Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("md.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("写 {} 失败: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("重命名到 {} 失败: {e}", path.display())
    })
}

// 在系统文件管理器里打开目录（不存在就先建）。
pub fn open_folder(path: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| format!("建目录失败: {e}"))?;
    #[cfg(windows)]
    let mut cmd = {
        let mut c = std::process::Command::new("explorer");
        c.arg(path);
        crate::proc::hide(&mut c);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(path);
        c
    };
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    };
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("打开 {} 失败: {e}", path.display()))
}

// ---- agent 文案 ----

// 本次任务：用户在文案里直接派下来的活。
//
// 有它 -> agent 走 `tba start` 新建一条「进行中 + 列2」的任务开工；
// 没有 -> agent 走 `tba claim` 去列1 队列领现成的。
//
// body 落盘成文件，文案里只给路径，让 agent 用 `--file` 引用。
// 目的是不让长正文在命令行里二次转义——手抄正文是这类流程最容易出错的地方。
#[derive(Clone, Default)]
pub struct TaskDraft {
    pub title: String,
    pub body: String,
    // 落盘后的绝对路径。空表示没落盘（纯 MCP 场景可以直接传 note）。
    pub body_path: String,
}

impl TaskDraft {
    pub fn is_empty(&self) -> bool {
        self.title.trim().is_empty() && self.body.trim().is_empty()
    }
}

// 文件名安全化：保留中英文数字和 - _，空白换 -，其余（/\:*?"<>|）丢掉。
fn safe_name(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().take(40) {
        if c.is_alphanumeric() || c == '-' || c == '_' {
            out.push(c);
        } else if c.is_whitespace() {
            out.push('-');
        }
    }
    if out.is_empty() {
        out.push_str("task");
    }
    out
}

// 把任务正文落盘到 data/tasks/<slug>.md，返回路径。
//
// 首行固定写成 `# <标题>`：这样 agent 用 `tba start --file <路径>` 时
// 标题可以从文件里推断出来，命令行上完全不用传标题，不会因为引号转义出错。
pub fn save_task_draft(store: &Store, title: &str, body: &str) -> Result<String, String> {
    let dir = store.root.join("tasks");
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建 tasks 目录失败: {e}"))?;
    let path = dir.join(format!("{}.md", safe_name(title)));
    // 正文如果自己已经以同名 `# 标题` 开头，就别再加一行，否则任务正文里标题会出现两遍。
    let mut rest = body.trim();
    if let Some((first, tail)) = rest.split_once('\n') {
        if first.trim().trim_start_matches('#').trim() == title.trim() {
            rest = tail.trim();
        }
    } else if rest.trim_start_matches('#').trim() == title.trim() {
        rest = "";
    }
    let mut s = String::new();
    s.push_str(&format!("# {}\n\n", title.trim()));
    if !rest.is_empty() {
        s.push_str(rest);
        s.push('\n');
    }
    std::fs::write(&path, s).map_err(|e| format!("写任务正文失败: {e}"))?;
    Ok(path.to_string_lossy().to_string())
}

// UI 上两个「复制 agent 文案」按钮的模式。
//
// 两个按钮的区别只在于「本次任务」草稿要不要带进文案：
// - ThisTask（复制agent文案(本次任务)）：带草稿，agent 用 `tba start` 开工；
// - Queue（复制agent文案(领列1任务)）：一律不带草稿，agent 只能去队列「未完成」领。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CopyMode {
    ThisTask,
    Queue,
}

// 按按钮模式决定「本次任务」草稿怎么组装。
//
// Queue 模式强制丢弃草稿：用户点了「领列1任务」就是想派 agent 去队列，
// 如果还把界面里残留的草稿带进去，agent 会新建任务而不是去领，行为就跑偏了。
pub fn draft_for_mode(store: &Store, raw: &str, mode: CopyMode) -> Option<TaskDraft> {
    let raw = match mode {
        CopyMode::ThisTask => raw,
        CopyMode::Queue => "",
    };
    if raw.trim().is_empty() {
        return None;
    }
    // 标题 = 第一行非空内容，去掉 `# ` 前缀，最多 60 字。
    let title = raw
        .lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| {
            l.trim()
                .trim_start_matches("# ")
                .trim()
                .chars()
                .take(60)
                .collect::<String>()
        })
        .unwrap_or_else(|| "本次任务".to_string());
    // 正文落盘：文案里只给路径，agent 用 --file 引用，不用手抄长正文。
    let body_path = save_task_draft(store, &title, raw).unwrap_or_default();
    Some(TaskDraft {
        title,
        body: raw.to_string(),
        body_path,
    })
}

// 中文版工作流程（准本）。
//
// 单测会跑一遍不变量，保证规则不被改坏。
//
// **写得短是硬指标**：文案每次开工都要整段贴给 agent，越长越贵。
// 所以 exit 码只讲一次、收尾规则不重复陈述、能省的括号解释全省。
fn workflow_text_zh(
    exe: &str,
    project_id: &str,
    cfg: &Config,
    draft: Option<&TaskDraft>,
    claimed: Option<&Claim>,
    memory_on: bool,
) -> String {
    let has_task = draft.map(|d| !d.is_empty()).unwrap_or(false);
    let mut s = String::new();
    s.push_str("## 工作流程（必守；不许自己改任务状态或看板列）\n");

    // 已领分支（老 go 路径）：任务已就绪，不要重复建。
    if let Some(c) = claimed {
        s.push_str(&format!(
            "1. 本轮任务已就绪：task_id `{}`，任务「{}」（状态「{}」→「{}」）。直接干，别重复建任务。\n",
            c.task_id, c.task_name, STAGE_TODO, STAGE_DOING
        ));
    } else if has_task {
        let d = draft.unwrap();
        let text_src = if d.body_path.is_empty() {
            "<上面的正文>".to_string()
        } else {
            format!("<文件 {} 的正文>", d.body_path)
        };
        // 用户派的活直接建任务；tag 由主代理分配 aN，绝不走已取消的 start/claim。
        s.push_str(&format!(
            "1. 有用户派的活：调 `tba_dispatch({{tag:\"aN\",title:\"{}\",brief:\"{}\"}})` 建任务并激活 subagent（续派复用原 tag）。别再领队列。\n",
            d.title.replace('"', "'"), text_src
        ));
    } else {
        // 默认常驻监听：列未完成 + 接新活都走 tba sub；用户回 9 由 tba 汇总未完成任务。
        s.push_str(&format!(
            "1. 没有现成任务：`{exe} task list --project {project_id}` 查「{0}」列未完成任务；派活调 `tba_dispatch({{tag,title,brief}})`（tag 用 aN，续派复用原 tag），bridge 自动激活 subagent。Run tba agent-map before dispatch; assign by advice & sub-agent relevance. `tba sub` 常驻监听并接用户新派活。用户回 9 = 汇总所有未完成任务（tba 列 task_id + 标题，状态转「{1}」），按汇总继续；不要自己 claim/take，也不许自编任务。\n",
            cfg.tasklist_queue, STAGE_DOING
        ));
    }

    // 第 2 步：开关开着才加「开工先读项目记忆」——关着时那句命令会直接报错。
    // 输出通道：agent 只写**备注**，不写评论。评论是用户的地盘。
    if memory_on {
        s.push_str(&format!(
            "2. 开工先读项目记忆：`{exe} memory --project {project_id}`。干活；最终答复写英文 ≤119 字符结论，bridge 自动写回任务备注+状态，不调 report 类命令（不写详情文件）。**写项目记忆用 `{exe} memory --project {project_id} --append \"...\" --section 踩坑`，不是写本地 note.md、不是 `tba mem`（mem 只是任务状态）**。**不写评论**（那是用户的通道）。\n"
        ));
    } else {
        s.push_str(&format!(
            "2. 干活；最终答复写英文 ≤119 字符结论，bridge 自动写回任务备注+状态，不调 report 类命令（不写详情文件）。**不写评论**（那是用户的通道）。\n"
        ));
    }

    // 第 3 步：数字协议由 tb 执行（agent 不解释、不跑 done），只有 1 收尾。
    // ask 默认挂后台常驻监听，所以这里不再有单独的 wait 一步。
    s.push_str(&format!(
        "3. 要用户输入：`{exe} ask <task_id> -q \"问题（纯文本选项，从 3 起编号）\"` 转「{0}」+列「{1}」；无 task_id 可直接 `{exe} ask -q`，tba 按当前会话解析目标。`{exe} ask` 的目标也可用 aN 代替 task_id（data/tag-map.json，不依赖 claim）。--done 转「已解决」+列「{4}」。别用 DSH `ask_user_question` 弹窗 / MCP `{exe} ask_user`（唤醒旧会话）。数字由 tb 执行：1=已完成→列{3}收尾（从已解决回 1 升级），2=先写记忆→列{2}，3+=有问题→列{2}，非数字→列{2}，0 废弃；只有 1 收尾。选项用纯文本编号，从 3 起；1/2 系统保留，占用会被拒。**主代理不在聊天问**。\n",
        STAGE_WAIT, cfg.tasklist_wait, cfg.tasklist_claim, cfg.tasklist_closed, cfg.tasklist_done
    ));

    // 第 4 步：做完必须交回用户。ask 立即返回，回复由聚合器握手唤醒会话。
    // 调用姿势单独抽出来，两个分支共用，免得只改一处、文案分叉。
    let ask_posture = "**ask 调用姿势**：`tba ask <task_id> --done` 写备注+已解决后立即返回；要用户拍板用 `-q` 转待回复；回复由 tba serve 聚合器经 wake 注入会话，不后台挂起、不 `--no-wait`、不重跑 ask。看回复 `tba events <task_id>`；会话窗回话先 `tba reply <task_id>` 推回进行中。只有回 1 收尾，不许 agent done/close。主代理确认必须当场 `tba ask -q` 转待回复，别停在进行中空等。
**回复减负**：读 `tba events` 分流卡→判层→落动作，**默认不读原文**，要看全文才 `tba events --full`；纯数字自己处理，实质需求转 subagent 读原文，要拍板走 `tba ask -q`；正文不进主代理上下文。";
    let handoff_memory = if memory_on { "有坑就 `{exe} memory --project {project_id} --append \"...\"`。" } else { "" };
    s.push_str(&format!(
        "4. 交回：子代理只写最终答复，不调 report 类命令；bridge 自动写回任务备注并改状态：Final answer: ≤119 chars, conclusion only; no send_message. End turn lead 对用户只跑 `{exe} lead report --text \"<一句结论>\"`，不转贴正文；再 `{exe} ask <task_id> --done` 转「{done}」+列「{done_list}」（要用户拍板用 `-q` 转待回复），**不许停在进行中**。exit 0=有回复 / 3=用户已收尾；`--once` 才可能 exit 2（用 `{exe} wait <task_id>` 续等，别重跑 ask）。{handoff_memory}**不许自己跑 `{exe} done`/`{exe} close` —— 只有用户能收尾**（明确要求才 `{exe} done <task_id>` / `{exe} close <task_id>`）；放弃用 `{exe} release <task_id>`。多会话先 `{exe} hello --name <名字>`。{ask_posture}\n",
        done = STAGE_DONE,
        done_list = cfg.tasklist_done,
    ));
    s
}

// 给 agent 的工作方式说明。两个 prompt 函数共用，避免文案分叉。
//
// draft 有值 = 用户在文案里派了活（走 start 新建）；
// draft 为空 = 让 agent 去队列领（走 claim）。
//
// **中文准本在 workflow_text_zh**，这里直接转调。
// 阶段名（未完成/进行中/...）保持中文——那是 Teambition 上的真实名字，改了 agent 对不上。
// 关键不变量一条不许丢（有单测守着）：只经 tb 改状态/列、别自建任务、
// 方案1 = agent 永不自动收尾（done/close 只能用户显式触发）、做完停在进行中等用户手动收尾；
// 无心跳超时回收、退出码 0/2/3。
fn workflow_text(
    exe: &str,
    project_id: &str,
    cfg: &Config,
    draft: Option<&TaskDraft>,
    claimed: Option<&Claim>,
    memory_on: bool,
) -> String {
    workflow_text_zh(exe, project_id, cfg, draft, claimed, memory_on)
}

// 文案里「本次任务」那一段。放在 header 之后、skill 之前——
// agent 第一眼就该知道这次要干什么，而不是先读一堆 skill 再去找任务。
// 结构标签用中文；标题/正文是用户自己的内容，原样保留。
fn task_section(d: &TaskDraft) -> String {
    let mut s = String::new();
    s.push_str(
        "## 本次任务（用户派的活 —— 不要去队列领）\n",
    );
    s.push_str(&format!(
        "标题: {}\n",
        d.title.trim()
    ));
    if !d.body_path.is_empty() {
        s.push_str(&format!(
            "正文文件: {}\n",
            d.body_path
        ));
    }
    let body = d.body.trim();
    if !body.is_empty() {
        s.push_str("\n正文:\n");
        if body.chars().count() > 4000 {
            let head: String = body.chars().take(4000).collect();
            s.push_str(&head);
            s.push_str(
                "\n\n...(正文过长已截断，完整内容见上面的正文文件)\n",
            );
        } else {
            s.push_str(body);
            s.push('\n');
        }
    }
    s.push('\n');
    s
}

// 文案正文。CLI 和 UI 两条路共用，避免两份文案走偏。
//
// **skill 不内联全文**：那曾是文案 token 的最大头（skill 越多越大越贵，
// 且每次发文案都要全量重发）。改成只列名字 + 一条按需读取命令，
// agent 用到哪个才 `tba skill <名字>` 读哪个，读哪个付哪个。
fn prompt_body(
    store: &Store,
    project_id: &str,
    project_name: &str,
    skills: &[SkillItem],
    draft: Option<&TaskDraft>,
    claimed: Option<&Claim>,
) -> String {
    let cfg = store.load_config();
    let mut s = prompt_head(store, project_id, project_name, skills, draft, false);
    let memory_on = store.load_tb_memory(project_id).enabled;
    let exe = prompt_exe_of(&cfg);
    s.push_str(&workflow_text(
        &exe, project_id, &cfg, draft, claimed, memory_on,
    ));
    s
}

/// 开工文案的**前半段**：项目头、记忆、skill 索引、通用能力。
///
/// 抽出来是为了让「直连模式」（`tba go --off`，不碰 Teambition）复用同一份内容——
/// 能力索引和编译参数是本地就能决定的东西，两种模式不该长得不一样。
/// 后半段的流程说明由调用方决定：走云端用 workflow_text，直连用 direct_workflow_text。
fn prompt_head(
    store: &Store,
    project_id: &str,
    project_name: &str,
    skills: &[SkillItem],
    draft: Option<&TaskDraft>,
    local_only: bool,
) -> String {
    let cfg = store.load_config();
    // 文案里路径要出现十几次，所以允许配一个短路径（如目录联接 D:\tb\tba.exe）。
    // 没配就用真实 exe 路径，行为跟以前一致。
    // 逻辑收在 prompt_exe_of 里，保证预览出来的命令和 agent 真收到的一致。
    let exe = prompt_exe_of(&cfg);
    let mem = store.memory_dir(project_id);
    // 共享记忆开关：开着就把「本地目录」换成「读云端记忆」的命令。
    // 开着还显示本地目录会误导 agent 去读一份已经不用的旧文件。
    // 直连模式（local_only）例外：那条命令要联网，一律给本地目录。
    let memory_on = store.load_tb_memory(project_id).enabled && !local_only;
    let mut s = String::new();
    // 直连模式可能没有项目绑定（目录没接 Teambition）。那时候别硬写一行空的
    // 「项目 ID: 」，也别给一条指向不存在目录的记忆路径——看着像坏了。
    let bound = !project_id.trim().is_empty();
    if bound {
        s.push_str(&format!("# 项目: {project_name}\n"));
        s.push_str(&format!("项目 ID: {project_id}\n"));
        if memory_on {
            s.push_str(&format!(
                "项目记忆（云端，存状态为 mem 的任务备注）: `{exe} memory --project {project_id}`\n"
            ));
        } else {
            s.push_str(&format!(
                "共享记忆目录: {}\n",
                mem.display()
            ));
        }
    } else {
        s.push_str(&format!(
            "# 项目: {project_name}（本地目录，没接 Teambition）\n"
        ));
    }
    s.push_str(&format!(
        "工具路径: {exe}\n\n"
    ));

    if let Some(d) = draft {
        if !d.is_empty() {
            s.push_str(&task_section(d));
        }
    }

    let enabled: Vec<&SkillItem> = skills.iter().filter(|k| k.on).collect();
    if enabled.is_empty() {
        s.push_str(
            "已启用 skill: 无\n\n",
        );
    } else {
        let names: Vec<&str> = enabled.iter().map(|k| k.name.as_str()).collect();
        s.push_str(&format!(
            "已启用 skill ({}): {}\n",
            enabled.len(),
            names.join(", ")
        ));
        s.push_str(&format!(
            "按需读一个（不要全读）: `{exe} skill <name> --project {project_id}`\n\n"
        ));
    }
    // 通用能力：本地、跨项目，和项目 skill 是两套东西（skill 存在云端、按项目隔离）。
    //
    // 一行一条「名字 + 何时用」：只列名字时 agent 猜不出用途（gui-notes 是干什么的？），
    // 等于没写这条能力；但正文也不能内联——5 条正文合计 2650 字符，全贴进去每次开工
    // 要多付 3 倍 token，而这一次多半一条都用不上。所以是索引 + 按需读。
    //
    // always 的条目（禁止弹命令行）是「动手前就得知道、等踩了坑再去读已经晚了」的红线，
    // 标【常驻】让它先被看见。
    // 项目级开关：这个项目取消勾选的能力不进文案（agent 搜不到就不会用）。
    let caps = crate::caps::enabled_for(store, project_id);
    if !caps.is_empty() {
        let w = caps
            .iter()
            .map(|c| c.name.chars().count())
            .max()
            .unwrap_or(4);
        s.push_str(&format!("通用能力，用到才读正文（`{exe} cap <名字>`）\n"));
        for c in &caps {
            let pad = " ".repeat(w.saturating_sub(c.name.chars().count()));
            let mark = if c.always { "【常驻】" } else { "" };
            let why = c.summary.as_str();
            s.push_str(&format!("- {}{}  {}{}\n", c.name, pad, mark, why));
        }
        s.push('\n');
    }
    s
}

/// 直连模式文案（`tba go --off`）：不经过 Teambition 的任务/等待环节，
/// 交流全在当前对话框里。能力索引跟正常开工文案是同一份。
pub fn direct_prompt(
    store: &Store,
    project_id: &str,
    project_name: &str,
    skills: &[SkillItem],
    draft: Option<&TaskDraft>,
) -> String {
    let cfg = store.load_config();
    let exe = prompt_exe_of(&cfg);
    let mut s = prompt_head(store, project_id, project_name, skills, draft, true);
    s.push_str(&direct_workflow_text(&exe, project_id));
    s
}

/// 直连模式的流程说明。
///
/// 为什么单独写一份而不是给 workflow_text 加开关：那一份通篇是 claim/take/beat/ask/wait，
/// 直连模式下这些一条都不该出现——留着只会让 agent 照着做然后卡住。
fn direct_workflow_text(exe: &str, project_id: &str) -> String {
    let mem = if project_id.trim().is_empty() {
        String::new()
    } else {
        format!(
            "\n需要记下来的东西写本地：`{exe} memory --project {project_id} --write \"...\"`。\n"
        )
    };
    format!(
        "## 交互方式（直连模式：不走 Teambition）\n\
         这次是 `--off`：**不领任务、不写备注、不改状态、不发邮件、不等回复**。\
         所有交流都在当前对话里完成。\n\n\
         1. 有拿不准的地方，直接问用户一句话，然后停下等回答。不要自己假设完就硬干。\n\
         2. 干完直接说结论：改了什么、验证了什么、还剩什么没做。不需要 `{exe} done` / `{exe} close`。\n\
         3. 不要调用 `{exe} claim / take / start / ask / wait / beat / done / close / note` ——\
         这些都要联网写 Teambition，直连模式下没有意义。\n\
         4. 分支、提交照常用 `{exe} git ...`（本地 git / GitButler）。\n\
         {mem}"
    )
}

// 「复制项目初始化文案」的内容：给一个**还没有** Teambition 项目的仓库用。
//
// 和开工文案是两件事：这份只管「项目存不存在 / 建没建 / 阶段齐不齐」，
// 不涉及任务队列，所以不带任务、不带 skill、不带记忆——那要等项目建好之后才有。
//
// 项目名不写死（传 None）：GUI 那个按钮只知道「要接入」，不知道 agent 跑在哪个仓库，
// 所以文案里让它先跑 `ensure-project --dry-run` 扫候选，再交用户拍板。
// 不这么做的后果是实打实踩过的：agent 拿目录名（甚至界面上的工具名 TBHub）当项目名，
// 一建就是个错名字的项目，后面还得删。
pub fn init_prompt(store: &Store, project_name: Option<&str>) -> String {
    let cfg = store.load_config();
    // 跟开工文案同一套路径策略：配了短命令就用短的（现在默认裸 `tba`）。
    let exe = if cfg.tool_path.trim().is_empty() {
        std::env::current_exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| "tba".to_string())
    } else {
        cfg.tool_path.trim().to_string()
    };
    // 有名字就固定用它；没有就走「先扫候选、用户拍板」的流程。
    let given = project_name.map(str::trim).filter(|s| !s.is_empty());
    let mut s = String::new();
    s.push_str(
        "# 给当前仓库接入 Teambition\n\
         「TBHub / tba」是工具名，**不是项目名**，不要拿它当项目名。\n\
         这个仓库还没接 Teambition。建项目之前先搞清楚它该叫什么：\n\n",
    );
    match given {
        Some(n) => s.push_str(&format!("1. 跑 `{exe} ensure-project --name \"{n}\"`\n")),
        None => {
            s.push_str(&format!("1. 在仓库根目录跑 `{exe} ensure-project --dry-run`\n"));
            s.push_str(
                "   它会扫这个目录（git remote、Cargo.toml / package.json / pyproject.toml / go.mod、\
                 子目录里的项目），把候选项目名连来源一起列出来，并标出 Teambition 里是否已有同名。\n\n",
            );
            s.push_str(
                "2. **把候选原样列给用户，让用户拍板**（编号 + 名字 + 来源）。\n  \
                 - 不要自己挑一个就用，也不要默认拿目录名。\n  \
                 - 只有一个候选也要问一次。\n  \
                 - 候选都不对（新仓库、目录名没意义）就问用户要叫什么；\
                 他要是只给了一句描述，你据此起 2~3 个名字再让他选。\n\n",
            );
            s.push_str(&format!(
                "3. 用户确认后（假设他选了 `<名字>`）：`{exe} ensure-project --name \"<名字>\"`\n"
            ));
        }
    }
    s.push_str(
        "   有同名项目就复用，没有就新建；两种都会补齐 7 个工作流状态\
         （未完成/进行中/待回复/已解决/已完成 + skill/mem）。\n",
    );
    s.push_str("   成功最后一行是 `项目就绪: <id>  <名字>（新建/复用）`。\n");
    s.push_str(&format!(
        "4. 用那个 id 继续：`{exe} prompt --project <id>`，照输出开工。\n\n"
    ));
    s.push_str(&format!(
        "之后在本目录直接跑 `{exe} prompt`（不带 --project）即可，id 已写进 .tba/project。\n\
         出错就把 stdout 原样报给用户：不要改 data/config.toml，不要自己拼 Teambition 接口。\n"
    ));
    s.push_str(&format!(
        "\n**更省事（陌生 agent）**：项目目录跑 `{exe}`（不带参数）扫候选，把候选交用户拍板；\
         之后只跑一条 `{exe} go --name \"<选定的>\"` 或 `{exe} sub --name \"<选定的>\"`，\
         建项目 + 补 7 状态 + 写绑定 + 补 AGENTS.md + 写 MCP 配置 + 当场开工/监听一次做完。\n"
    ));
    s.push_str(&format!(
        "\n**建完项目要给用户的东西**：输出里的「项目链接」（`https://www.teambition.com/project/<id>`）。\n\
         6 个看板列直接用中文状态名：未完成、进行中、待回复、已解决、已完成、记忆，\n\
         由 tba 用新版 MCP 自动补齐（老项目的数字列 1~5 会自动改名），正常不用人管；\n\
         只有输出里出现「✗ 自动补列没完全成功」和「兜底：手动补这 6 个看板列」时，\n\
         才把链接和那段兜底步骤原样转给用户，让他在链接里补缺的列。不要自己拼接口建列。\n\
         以后每次 `{exe} go` 都会自动再查再补一次。\n"
    ));
    s
}
// ---- tb go：一句话开工 ----
// 「任务在等回复，但没人接了」的阈值：只给 `tba inbox` 标「等待中断」，
// 不再拦自动领任务（tba 已取消自动领单）。
pub const ORPHAN_WAIT_SECS: i64 = 60;
// 工作空间入口的非 bootstrap 内容（入口流程 + 回复风格）合并为一块，
// 只留这一个标记；bootstrap 单独一块、带版本。
const AGENT_MARK: &str = "<!-- tba:agent";
// 历史标记，只用于把老文件的三块迁到新的单块；新生成的文件不再写这三个标记。
const LEGACY_MARKS: [&str; 3] = ["<!-- tba:entry", "<!-- tba:rules", "<!-- tba:ultracave"];
// 只在测试夹具里拼老三块文案用；生产逻辑统一走 LEGACY_MARKS。
#[cfg(test)]
const ENTRY_MARK: &str = LEGACY_MARKS[0];
#[cfg(test)]
const RULES_MARK: &str = LEGACY_MARKS[1];

// 固定生成文案的版本指纹。绑定 crate 版本，发版才变。
// 新结构：begin/end 一对标记包住全部自动生成文案，两者都带当前版本；
// 版本门读 begin 的版本，end 作一致性校验。手写内容整体在 end 之后。
const ENTRY_VERSION: &str = env!("CARGO_PKG_VERSION");
const BEGIN_MARK: &str = "<!-- tba:begin";
const END_MARK: &str = "<!-- tba:end";
fn begin_line() -> String { format!("{BEGIN_MARK} v{ENTRY_VERSION} -->") }
fn end_line() -> String { format!("{END_MARK} v{ENTRY_VERSION} -->") }

// 当前目录是不是 git 仓库（向上找 .git；worktree 里 .git 是文件，用 exists 一并覆盖）。
// 用来区分「项目目录」和「随手打开的目录」——后者不该去猜 Teambition 项目。
fn is_git_repo() -> bool {
    let mut dir = std::env::current_dir().ok();
    while let Some(d) = dir {
        if d.join(".git").exists() {
            return true;
        }
        dir = d.parent().map(|p| p.to_path_buf());
    }
    false
}

// 入口文件里该写哪条命令：配了短路径就用短的，否则用裸 `tba`。
pub fn entry_cmd(store: &Store) -> String {
    let cfg = store.load_config();
    let t = cfg.tool_path.trim();
    if t.is_empty() {
        "tba".to_string()
    } else {
        t.to_string()
    }
}

/// 开工文案里 exe 的写法：配了 `tool_path` 就用它，否则用裸 `tba`。
///
/// 不写本机绝对路径。那个路径换台设备就失效，agent 会为了验证它去全盘搜 exe。
/// 裸命令靠 PATH：装包时已把安装目录写进用户 PATH，跑不通就直接报错，
/// agent 把错误原样报给用户即可，不需要预先确认文件在哪。
///
/// 「查看文案」这类预览必须走这里——另算一份就会和 agent 实际收到的对不上。
fn prompt_exe_of(cfg: &crate::config::Config) -> String {
    if cfg.tool_path.trim().is_empty() {
        "tba".to_string()
    } else {
        cfg.tool_path.trim().to_string()
    }
}

// 在指定目录补一个 AGENTS.md 入口。两个块各自检测标记，缺哪个补哪个。
// 失败不报错：入口文件只是省几个字，没有它 `tba g` 一样能跑。
pub fn ensure_entry_in(store: &Store, dir: &std::path::Path) -> Option<std::path::PathBuf> {
    ensure_entry_at(dir, &entry_cmd(store))
}

/// tba refresh：把当前目录 AGENTS.md 的 tba 自动块用生成器重刷成最新。
/// 默认保留用户手写内容；force=true 整份重建（用户手写内容丢弃，只留 tba 块）。
/// 复用 ensure_entry_at：它本就会在版本判定失效时清旧块重写；这里只负责把判定弄失效。
pub fn refresh_agents_at(dir: &std::path::Path, cmd: &str, force: bool) -> Option<std::path::PathBuf> {
    let path = dir.join("AGENTS.md");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let mut stale = old.clone();
    // 摘掉 begin/end 的版本号让版本门失效，ensure_entry_at 会整段重写；
    // 只动版本标记，块外用户内容一个字不碰。
    stale = stale.replace(&begin_line(), BEGIN_MARK);
    stale = stale.replace(&end_line(), END_MARK);
    if force { stale = String::new(); }
    std::fs::write(&path, stale).ok()?;
    let r = ensure_entry_at(dir, cmd);
    let final_content = std::fs::read_to_string(&path).unwrap_or_default();
    if final_content == old {
        // 内容逐字未变：幂等，不写备份。
        return None;
    }
    // 内容确实变化：覆盖式单份备份，方便找回手改（静默 refresh 同样走这里）。
    let bak = dir.join("AGENTS.md.tba.bak");
    let _ = std::fs::write(&bak, &old);
    let _ = r;
    Some(path)
}

fn ensure_entry_file(store: &Store) -> Option<std::path::PathBuf> {
    let dir = std::env::current_dir().ok()?;
    ensure_entry_in(store, &dir)
}

const BOOTSTRAP_MARK: &str = "<!-- tba:bootstrap";

// 迁移用：从 mark 删到下一个 `<!-- tba:` 标记之前（不含）。
// 用来清掉合并块及旧的手动 `<!-- user:ultracave -->` 节——它们内部有 `## ` 子标题，
// 按「下一个 `## `」会被子标题截断，所以按下一个 tba 标记收边界。
fn strip_marker_block_to_next_tba(s: &str, mark: &str) -> String {
    let Some(start) = s.find(mark) else {
        return s.to_string();
    };
    let after = start + mark.len();
    let end = s[after..]
        .find("\n<!-- tba:")
        .map(|i| after + i)
        .unwrap_or(s.len());
    format!("{}{}", &s[..start], &s[end..])
}

// 风格段的两个历史/当前标题。合并块里风格是最后一段，用户内容在它之后。
const STYLE_HEADS: [&str; 2] = ["## 默认回复风格：ultracave", "## 默认回复风格：简洁"];

// 删掉一个合并块。不能简单删到下一个 `<!-- tba:`（会把块后用户正文一起吞掉），
// 也不能删到下一个 `## `（块内就有三个）。合块顺序固定，风格是最后一段，
// 从风格标题往下找下一个用户标题 / tba 标记作边界。
fn strip_agent_block(s: &str) -> String {
    let Some(start) = s.find(AGENT_MARK) else {
        return s.to_string();
    };
    let after = start + AGENT_MARK.len();
    let style = STYLE_HEADS.iter().find_map(|h| {
        s[after..]
            .match_indices(h)
            .map(|(p, _)| after + p)
            .find(|&p| p == 0 || s[..p].ends_with('\n'))
    });
    let Some(style) = style else {
        // 手改坏的块找不到风格段：退回「删到下一个 tba 标记」，至少不留半个块。
        return strip_marker_block_to_next_tba(s, AGENT_MARK);
    };
    let tail = &s[style..];
    let end = tail
        .find("\n## ")
        .or_else(|| tail.find("\n<!-- tba:"))
        .map(|i| style + i)
        .unwrap_or(s.len());
    format!("{}{}", &s[..start], &s[end..])
}

// 清掉历史 refresh 留下的「无标记 ultracave 残留」：正文里有行首的
// `## 默认回复风格：ultracave` 但前面没有 `<!-- tba:` 标记。这些是旧版
// 按「下一个 `## `」截断后剩下的，strip_marker_block_to_next_tba
// 找不到 mark 删不掉。必须在删完带标记真块之后调用，那时剩下的全是残留。
// 只认行首标题，避免命中正文里反引号中的同名引用。
fn strip_unmarked_ultracave(s: &str) -> String {
    // 行首标题位置（含开头），从后往前删，避免删除影响前面的下标。
    let mut heads: Vec<(usize, usize)> = Vec::new();
    for head in STYLE_HEADS {
        heads.extend(
            s.match_indices(head)
                .filter(|(p, _)| *p == 0 || s[..*p].ends_with('\n'))
                .map(|(p, _)| (p, head.len())),
        );
    }
    heads.sort_by_key(|(p, _)| std::cmp::Reverse(*p));
    // 同一位置只会被一个标题命中，但保险起见去重。
    heads.dedup_by_key(|(p, _)| *p);
    let mut out = s.to_string();
    for &(pos, len) in &heads {
        let after = pos + len;
        let rest = &out[after..];
        let end_rel = rest
            .find("\n## ")
            .or_else(|| rest.find("\n<!-- tba:"))
            .map(|i| i + 1)
            .unwrap_or(rest.len());
        out = format!("{}{}", &out[..pos], &out[after + end_rel..]);
    }
    out
}

// 旧版生成器落盘的无标记 `## 红线` 整段：从行首标题删到下一个行首 `## `
// 或 tba 标记之前（边界本身保留），避免吞掉后面的 `## 详细流程` 等用户标题。
// 只认行首标题，避免命中正文里反引号中的同名引用。
fn strip_unmarked_redline(s: &str) -> String {
    let head = "## 红线";
    let Some(pos) = s
        .match_indices(head)
        .map(|(p, _)| p)
        .find(|&p| p == 0 || s[..p].ends_with('\n'))
    else {
        return s.to_string();
    };
    let after = pos + head.len();
    let rest = &s[after..];
    let end_rel = rest
        .find("\n## ")
        .or_else(|| rest.find("\n<!-- tba:"))
        .map(|i| i + 1)
        .unwrap_or(rest.len());
    format!("{}{}", &s[..pos], &s[after + end_rel..])
}

// 极简版。原因（用户原话）：主代理上下文不能太长，我怕他主代理先抽风或者出问题。
// 2588 字符的旧块占常驻上下文 27%；模型本就不稳定遵守，砍到只留「中文回复」四字。
// 合并进 tba:agent 单块，不再单独带 tba:ultracave 标记。
const ULTRACAVE_BODY: &str = "中文回复\n";

// 入口块正文：逐字对齐用户给的 Untitled-1.txt（用户原话「按这个改」）。
// 只放文案；begin/end 标记与版本指纹由生成器包在外面。
// 新子代理省略 --tag：tba 自动分配递增 aN 并跳过其它 session 的旧 tag。
// 老入口块靠这个哨兵触发一次刷新（版本不变也要生效）。
const ENTRY_TAG_SENTINEL: &str = "aN/xx大师 tag by relevance";
const ENTRY_BODY: &str = r#"tba on PATH, skip exe search; websearch if unsure or docs missing. If doubt, choices, irreversible acts, ask user via `tba ask -q "..."`. Start options at 3; 1,2 reserved for system.

Lead: Delegate all to subagents; lead coordinates, closes, reports only. No code read/edit or non-tba commands except trivial fixes. Before dispatch, run `tba agent-map` and then call `tba_dispatch({tag,title,brief})` with aN/xx大师 tag by relevance; reuse tag to resume. No manual direct subagent calls, no detail files. Fix trivial issues in lead. final answer ≤200 chars.

Subagent: system auto-forwards your last answer unless you `send_message` to peers; keep the last answer brief."#;

fn ensure_entry_at(dir: &std::path::Path, _cmd: &str) -> Option<std::path::PathBuf> {
    let path = dir.join("AGENTS.md");
    // bootstrap 的标记行检查放到版本门之后：refresh 就是靠摘掉 bootstrap 的版本
    // 让门失效来触发全量重写；若在这里先补回版本，门会误判为最新而不重写。
    // 裸命令，不写本机绝对路径。那个路径换台设备就失效，会逼 agent 全盘搜 exe。

    // 入口块：只保留操作规则，砍掉重复语气词和原因解释（原因按需读 cap/skill）。
    // 入口块：保留全部操作规则，只压重复语气词与原因解释。
    // 入口块：保留全部操作规则，只压重复语气词与原因解释（原因按需读 cap/skill）。
    // 入口块正文直接取常量，不再用 {exe} 占位；目标文案里命令一律写作 `tba`。
    let entry = ENTRY_BODY;

    let mut old = std::fs::read_to_string(&path).unwrap_or_default();

    // 版本门：begin/end 都带当前版本才算最新（end 作一致性校验）。先查再剥离。
    let begin_ok = old.lines().any(|l| l.trim() == begin_line());
    let end_ok = old.lines().any(|l| l.trim() == end_line());
    // 转发脚本只写 `tba.exe`，不带本机绝对路径，换设备一样能用。
    let shim = dir.join("tba.cmd");
    let shim_text = "@echo off\r\ntba.exe %*\r\n";
    if std::fs::read_to_string(&shim).unwrap_or_default() != shim_text {
        let _ = std::fs::write(&shim, shim_text);
    }
    if begin_ok && end_ok && old.contains(ENTRY_TAG_SENTINEL) {
        // 已是新格式、版本当前且带新派活口径：不动文件（幂等）。
        return None;
    }

    // 迁移：清掉新结构的 begin..end 整段（重生成时整段替换，手写内容在外面）。
    if let Some(b) = old.find(BEGIN_MARK) {
        if let Some(e) = old[b..].find(END_MARK) {
            let e = b + e + END_MARK.len();
            let e = old[e..].find('\n').map(|i| e + i + 1).unwrap_or(e);
            old = format!("{}{}", &old[..b], &old[e..]);
        }
    }
    // 旧结构残留：bootstrap 行 / agent 合并块 / legacy 三标记 / user:ultracave / 无标记风格 / 红线。
    // 旧 bootstrap 块：从标记行删到下一个行首二级标题 / tba 标记之前（含正文），
    // 不能只删标记行——正文残留会被当成手写内容留在 end 之后。
    if let Some(pos) = old.find(BOOTSTRAP_MARK) {
        let after = pos + BOOTSTRAP_MARK.len();
        // 两个边界取更早的：手写二级标题或下一个 tba 标记，绝不跨过任一边界。
        let end = match (old[after..].find("\n## "), old[after..].find("\n<!-- tba:")) {
            (Some(a), Some(b)) => after + a.min(b) + 1,
            (Some(a), None) => after + a + 1,
            (None, Some(b)) => after + b + 1,
            (None, None) => old.len(),
        };
        old.replace_range(pos..end, "");
    }
    old = strip_marker_block_to_next_tba(&old, "<!-- user:ultracave");
    while old.contains(AGENT_MARK) { old = strip_agent_block(&old); }
    for mark in LEGACY_MARKS { old = strip_marker_block_to_next_tba(&old, mark); }
    old = strip_unmarked_ultracave(&old);
    old = strip_unmarked_redline(&old);
    while old.contains("\n\n\n") { old = old.replace("\n\n\n", "\n\n"); }

    // 重写：begin/end 包住全部自动生成文案；手写内容整体放 end 之后。
    let mut s = format!("{}\n", begin_line());
    s.push_str(&entry);
    s.push_str("\n");
    s.push_str(ULTRACAVE_BODY.trim_end());
    s.push_str("\n");
    s.push_str(&end_line());
    let rest = old.trim();
    if !rest.is_empty() {
        s.push_str("\n\n");
        s.push_str(rest);
    }
    s.push_str("\n");
    std::fs::write(&path, s).ok()?;
    Some(path)
}


pub fn agent_prompt(
    store: &Store,
    project_id: &str,
    project_name: &str,
    draft: Option<&TaskDraft>,
) -> Result<String, String> {
    // 不吞错误：读不到 skill 要让用户看到原因，而不是默默生成一份没有 skill 的文案
    let skills = list_skills(store, project_id)?;
    Ok(prompt_body(
        store, project_id, project_name, &skills, draft, None,
    ))
}

// 供 UI 用：从已有 skill 列表直接生成文案，不再请求网络。
pub fn agent_prompt_from(
    store: &Store,
    project_id: &str,
    project_name: &str,
    skills: &[SkillItem],
    draft: Option<&TaskDraft>,
) -> String {
    prompt_body(store, project_id, project_name, skills, draft, None)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    // 这些 lead 测试要改 TBA_AGENT 进程环境变量，并行跑会互相踩：
    // 用一把锁把它们串起来（Rust 1.77+ LazyLock；老工具链则用 OnceLock）。
    pub(crate) static LEAD_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn skill_and_mem_states_are_end_kind() {
        // skill/mem 是结束态：无论有没有 start 状态，kind 都必须是 end。
        assert_eq!(stage_kind(SKILL_STATE, false), "end");
        assert_eq!(stage_kind(SKILL_STATE, true), "end");
        assert_eq!(stage_kind(MEMORY_STATE, false), "end");
        assert_eq!(stage_kind(MEMORY_STATE, true), "end");
        // 阶段口径不变。
        assert_eq!(stage_kind(STAGE_TODO, false), "start");
        assert_eq!(stage_kind(STAGE_TODO, true), "unset");
        assert_eq!(stage_kind(STAGE_DOING, false), "unset");
        assert_eq!(stage_kind(STAGE_WAIT, false), "unset");
        // 已解决改为进行态（unset）：父任务已解决时仍可挂子任务。
        assert_eq!(stage_kind(STAGE_DONE, false), "unset");
        assert_eq!(stage_kind(STAGE_CLOSED, false), "end");
    }

    #[test]
    fn stage_kind_change_only_reconciles_stale_fixed_stages() {
        assert_eq!(stage_kind_change(STAGE_DONE, "end", true), Some("unset".to_string()));
        assert_eq!(stage_kind_change(STAGE_DONE, "unset", true), None);
        assert_eq!(stage_kind_change(STAGE_TODO, "start", false), None);
        assert_eq!(stage_kind_change(STAGE_TODO, "start", true), None);
        assert_eq!(stage_kind_change(STAGE_TODO, "unset", false), Some("start".to_string()));
        assert_eq!(stage_kind_change(STAGE_CLOSED, "unset", true), Some("end".to_string()));
        assert_eq!(stage_kind_change(SKILL_STATE, "unset", false), None);
        assert_eq!(stage_kind_change(MEMORY_STATE, "unset", false), None);
        assert_eq!(stage_kind_change("setting", "unset", false), None);
    }

    #[test]
    fn stage_kind_upsert_keeps_id_and_pos() {
        let s = StageInfo {
            id: "tfs-done".into(),
            name: STAGE_DONE.into(),
            kind: "end".into(),
            pos: "327680".into(),
        };
        let got = stage_kind_upsert(&s, "unset");
        let row = &got["upsert"][0];
        assert_eq!(row["_id"], json!("tfs-done"));
        assert_eq!(row["name"], json!(STAGE_DONE));
        assert_eq!(row["kind"], json!("unset"));
        assert_eq!(row["pos"], json!(327680));
        assert!(row.get("remove").is_none());

        let s2 = StageInfo {
            id: s.id.clone(),
            name: s.name.clone(),
            kind: s.kind.clone(),
            pos: String::new(),
        };
        let got2 = stage_kind_upsert(&s2, "unset");
        assert!(got2["upsert"][0].get("pos").is_none());
    }

    #[test]
    fn agent_tagged_title_is_idempotent_and_swappable() {
        assert_eq!(agent_tagged_title("agent-21", "原任务"), "agent-21:原任务");
        // 重复派同一个 tag 不叠加。
        assert_eq!(
            agent_tagged_title("agent-21", "agent-21:原任务"),
            "agent-21:原任务"
        );
        // 换 tag 覆盖旧前缀，不残留。
        assert_eq!(
            agent_tagged_title("agent-22", "agent-21:原任务"),
            "agent-22:原任务"
        );
        // 空 tag 在调用处就不会调到这里；仍保证不改标题。
        assert_eq!(agent_tagged_title("  ", "原任务"), "原任务");
        // 标题里别的冒号不当成子代理前缀。
        assert_eq!(agent_tagged_title("agent-21", "a:b"), "agent-21:a:b");
    }

    // aN -> task_id 只读 tag-map.json；claim 台账清空也能解析。
    #[test]
    fn task_id_for_agent_tag_is_claim_free() {
        let store = tmp_store("tag-resolve-claimfree");
        assert!(store.load_claims().is_empty());
        assert_eq!(task_id_for_agent_tag(&store, "a6"), None);
        store.set_tag_binding("a6", "task-a6", "", "p-1").unwrap();
        assert_eq!(task_id_for_agent_tag(&store, "a6").as_deref(), Some("task-a6"));
        // 普通 task_id / 非 aN 字符串不误命中。
        assert_eq!(task_id_for_agent_tag(&store, "task-a6"), None);
        assert_eq!(task_id_for_agent_tag(&store, "abc"), None);
    }

    // 用户指定 aN（字面 a1/a2）作为外部命令标签，同时兼容老 agent-N。
    #[test]
    fn agent_tag_accepts_literal_a_n() {
        assert!(is_agent_tag("a1"));
        assert!(is_agent_tag("a21"));
        assert!(is_agent_tag("agent-2"));
        assert!(!is_agent_tag("a"));
        assert!(!is_agent_tag("abc"));
        assert!(!is_agent_tag("agent-"));
        assert_eq!(agent_tagged_title("a2", "a1:原任务"), "a2:原任务");
        assert_eq!(agent_tagged_title("a3", "agent-1:原任务"), "a3:原任务");
        assert_eq!(tag_prefix_of_title("lead: 汇报"), None);
    }

    // 同 agent-N 只留一条活动 claim：第二次打同 tag 合并进旧 claim，新 claim 收尾。
    #[test]
    fn agent_tag_dedupe_merges_into_existing_active_claim() {
        let store = tmp_store("tag-dedupe-merge");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let a = "s-dedupe";
        let mut old = peer_claim("clm-old", "旧任务", "running", a, &now);
        old.project_id = "p-dedupe".into();
        store.append_claim(&old).unwrap();
        store.set_agent_tag(&old.task_id, "agent-1").unwrap();
        let mut fresh = peer_claim("clm-new", "新需求", "running", a, &now);
        fresh.project_id = "p-dedupe".into();
        store.append_claim(&fresh).unwrap();

        let new_c = store.get_claim("clm-new").unwrap();
        let (used, reused) = apply_agent_tag_reuse(&store, &new_c, "agent-1").unwrap();
        assert!(reused, "同 tag 该复用旧 claim");
        assert_eq!(used.claim_id, "clm-old");

        let merged = store.get_claim("clm-old").unwrap();
        assert_eq!(store.agent_tag(&merged.task_id), "agent-1", "tag 该留在 TaskState");
        assert_eq!(merged.task_name, "agent-1:新需求", "旧标题该更新为新标题");
        assert_eq!(store.get_claim("clm-new").unwrap().stage_to, STAGE_DONE, "新 claim 该被收尾");
        let active = store.active_claims().into_iter().filter(|c| c.project_id == "p-dedupe").count();
        assert_eq!(active, 1, "同项目同 tag 只该留一条活动 claim");
    }

    // 旧 claim 已 done 不算活动，允许新建同 tag。
    #[test]
    fn agent_tag_dedupe_ignores_done_claim() {
        let store = tmp_store("tag-dedupe-done");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let a = "s-dedupe-done";
        let mut old = peer_claim("clm-done", "旧完成", "done", a, &now);
        old.project_id = "p-dedupe".into();
        store.append_claim(&old).unwrap();
        store.set_agent_tag(&old.task_id, "agent-2").unwrap();
        let mut fresh = peer_claim("clm-fresh", "新任务", "running", a, &now);
        fresh.project_id = "p-dedupe".into();
        store.append_claim(&fresh).unwrap();

        let new_c = store.get_claim("clm-fresh").unwrap();
        let (used, reused) = apply_agent_tag_reuse(&store, &new_c, "agent-2").unwrap();
        assert!(!reused, "旧 claim 已 done，不该复用");
        assert_eq!(used.claim_id, "clm-fresh");
        let active = find_active_claim_by_tag(&store, "p-dedupe", "agent-2").unwrap();
        assert_eq!(active.claim_id, "clm-fresh", "新 claim 才该是活动 agent-2");
    }

    // lead 任务（task_name 以 lead: 开头）不被子代理去重误伤。
    #[test]
    fn agent_tag_dedupe_spares_lead_claim() {
        let store = tmp_store("tag-dedupe-lead");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let a = "s-dedupe-lead";
        let mut lead = peer_claim("clm-lead", "lead: 收尾", "running", a, &now);
        lead.project_id = "p-dedupe".into();
        store.append_claim(&lead).unwrap();
        store.set_agent_tag(&lead.task_id, "agent-3").unwrap();
        let mut fresh = peer_claim("clm-new", "子任务", "running", a, &now);
        fresh.project_id = "p-dedupe".into();
        store.append_claim(&fresh).unwrap();

        let new_c = store.get_claim("clm-new").unwrap();
        let (used, reused) = apply_agent_tag_reuse(&store, &new_c, "agent-3").unwrap();
        assert!(!reused, "lead 不该被子代理去重命中");
        assert_eq!(used.claim_id, "clm-new");
        assert_eq!(store.get_claim("clm-lead").unwrap().stage_to, STAGE_DOING);
    }

    #[test]
    fn parse_add_task_handles_both_phrases_and_optional_project() {
        assert_eq!(
            parse_add_task("添加一个任务：修 CI"),
            Some(AddTaskRequest { project: None, title: "修 CI".into() })
        );
        assert_eq!(
            parse_add_task("给 tba-cli 项目添加一个任务: 补文档"),
            Some(AddTaskRequest {
                project: Some("tba-cli 项目".into()),
                title: "补文档".into(),
            })
        );
        assert_eq!(
            parse_add_task("请给xx添加一个任务，做测试"),
            Some(AddTaskRequest {
                project: Some("xx".into()),
                title: "做测试".into(),
            })
        );
        assert_eq!(parse_add_task("添加一个任务列表"), None);
        assert_eq!(parse_add_task("添加一个任务："), None);
    }

    #[test]
    fn match_project_id_prefers_exact_then_bare_name() {
        let projects = vec![
            ("id-1".to_string(), "tba-cli".to_string()),
            ("id-2".to_string(), "tba-cli-test".to_string()),
        ];
        assert_eq!(match_project_id(&projects, "tba-cli"), Some("id-1".into()));
        assert_eq!(match_project_id(&projects, "tba-cli项目"), Some("id-1".into()));
        // 唯一包含匹配可用；两个都命中就不猜。
        assert_eq!(match_project_id(&projects, "tba"), None);
        assert_eq!(match_project_id(&projects, "tba-cli-test"), Some("id-2".into()));
    }

    #[test]
    fn watch_baseline_resets_when_claim_leaves_waiting() {
        // 场景：用户不回邮件也不回评论，直接在会话窗打字 → agent 跑 tba reply
        // 清掉 ask_at。同一个常驻监听从 waiting 切到 running，基准必须换成
        // 「刚切过去」的时刻，不能拿几小时前的进程启动时刻去重放历史评论。
        let mut b = WatchBaseline {
            since: "T0".into(),
            prev_ask: None,
        };
        assert_eq!(b.observe(true, "ASK1", "T0"), "ASK1");
        assert_eq!(b.observe(true, "ASK1", "T1"), "ASK1", "状态没变就不重置");

        assert_eq!(b.observe(false, "", "T2"), "T2", "切进 running 要重置基准");
        assert_eq!(b.observe(false, "", "T3"), "T2", "没再切换就别每轮重置");

        assert_eq!(
            b.observe(true, "ASK2", "T4"),
            "ASK2",
            "再次 ask 要用新的提问时刻"
        );
    }

    // 项目链接 + 看板列结果：create / go / init 共用这一份，缺一样都算回归。
    #[test]
    fn project_url_uses_project_path_and_id() {
        assert_eq!(
            project_url("abc123"),
            "https://www.teambition.com/project/abc123"
        );
        assert_ne!(project_url("abc123"), task_url("abc123"));
    }

    fn ready_result(names: &[&str]) -> TasklistResult {
        TasklistResult {
            names: names.iter().map(|s| s.to_string()).collect(),
            created: Vec::new(),
            renamed: Vec::new(),
            errors: Vec::new(),
        }
    }

    #[test]
    fn tasklist_result_ok_requires_no_errors_and_all_six() {
        // 顺序不强制、允许多余列（真实 TBA 项目里还有测试列「6」和「未分类」）。
        let mut r = ready_result(&["6", "已完成", "已解决", "待回复", "进行中", "未完成", "未分类", "记忆"]);
        assert!(r.ready());
        assert!(r.ok());
        r.errors.push("建列「已完成」失败: 权限不足".into());
        assert!(!r.ok(), "有失败就不算全部搞定，得给兜底引导");
        assert!(!ready_result(&["未完成", "进行中", "待回复", "已解决", "已完成"]).ready(), "缺记忆列不算齐");
        assert!(!ready_result(&["1", "2", "3", "4", "5", "6"]).ready());
    }

    #[test]
    fn tasklist_guidance_is_quiet_in_go_when_all_six_exist() {
        let r = ready_result(&["已完成", "待回复", "未完成", "已解决", "进行中", "记忆"]);
        assert_eq!(tasklist_guidance("p1", &r, false), "", "每次 go 别刷屏");
        // create / init 是「建完项目」的动作，仍要给链接。
        let s = tasklist_guidance("p1", &r, true);
        assert!(s.contains("https://www.teambition.com/project/p1"));
        assert!(s.contains("已齐全"));
        assert!(!s.contains("兜底"));
    }

    #[test]
    fn tasklist_guidance_reports_auto_created_columns() {
        let r = TasklistResult {
            names: vec!["未完成", "进行中", "待回复", "已解决", "已完成", "记忆"]
                .into_iter()
                .map(String::from)
                .collect(),
            created: vec!["待回复".into(), "已解决".into(), "已完成".into()],
            renamed: Vec::new(),
            errors: Vec::new(),
        };
        assert!(r.ok());
        let s = tasklist_guidance("p1", &r, false);
        assert!(s.contains("https://www.teambition.com/project/p1"));
        assert!(s.contains("已自动补齐看板列: 待回复, 已解决, 已完成"));
        assert!(s.contains("新建 3 个"));
        assert!(!s.contains("兜底"), "补齐成功就别再给手动步骤");
    }

    #[test]
    fn tasklist_guidance_falls_back_to_manual_when_auto_create_failed() {
        let r = TasklistResult {
            names: vec!["未完成".into(), "进行中".into()],
            created: Vec::new(),
            renamed: Vec::new(),
            errors: vec!["这个 MCP 工具集没有 task-list-create（老版本服务端）".into()],
        };
        assert!(!r.ok());
        let s = tasklist_guidance("p1", &r, false);
        assert!(s.contains("https://www.teambition.com/project/p1"));
        assert!(s.contains("✗ 自动补列没完全成功"));
        assert!(s.contains("task-list-create"));
        assert!(s.contains("当前看板列: 未完成, 进行中"));
        assert!(s.contains("还缺: 待回复, 已解决, 已完成, 记忆"));
        for w in ["未完成", "进行中", "待回复", "已解决", "已完成", "记忆"] {
            assert!(s.contains(w), "兜底引导里少了 {w}");
        }
    }

    #[test]
    fn tasklist_guidance_does_not_claim_missing_columns_when_query_failed() {
        let r = TasklistResult {
            names: Vec::new(),
            created: Vec::new(),
            renamed: Vec::new(),
            errors: vec!["查不到看板列: 超时".into()],
        };
        assert!(r.unknown());
        let s = tasklist_guidance("p1", &r, false);
        assert!(s.contains("查不到看板列"));
        assert!(!s.contains("还缺:"), "没拿到列清单就别谎报缺哪几列");
        assert!(!s.contains("当前看板列"));
        assert!(s.contains("已完成") && s.contains("记忆"), "查不到也要给完整兜底步骤");
    }

    // 外部收尾判定：用户网页手动改状态、或拖到「已解决」/「已完成」列，都算已完成。
    // 列名现在用中文状态名，列优先于状态名（可能只拖了列没改状态）。
    #[test]
    fn external_done_by_detects_manual_completion() {
        let cfg = crate::config::Config::default(); // done="已解决" closed="已完成"
        // 只拖列、状态还是「进行中」也算完成
        assert_eq!(external_done_by("进行中", "已解决", &cfg), Some("done"));
        assert_eq!(external_done_by("进行中", "已完成", &cfg), Some("closed"));
        // 只改状态、列还在「未完成」也算完成
        assert_eq!(external_done_by("已解决", "未完成", &cfg), Some("done"));
        assert_eq!(external_done_by("已完成", "未完成", &cfg), Some("closed"));
        // 待回复任务被拖进列4/5 也要识别（tba sub 每轮扫活动 claim 的核心场景）。
        assert_eq!(external_done_by("待回复", "已解决", &cfg), Some("done"));
        assert_eq!(external_done_by("待回复", "已完成", &cfg), Some("closed"));
        // 列和状态冲突时列优先：拖到「已完成」列=关闭
        assert_eq!(external_done_by("已解决", "已完成", &cfg), Some("closed"));
        // 没收尾的都不算
        assert_eq!(external_done_by("未完成", "未完成", &cfg), None);
        assert_eq!(external_done_by("进行中", "进行中", &cfg), None);
        assert_eq!(external_done_by("待回复", "待回复", &cfg), None);
        // 空列名（数据源没有看板列维度）时退化成只看状态
        assert_eq!(external_done_by("已解决", "", &cfg), Some("done"));
        assert_eq!(external_done_by("进行中", "", &cfg), None);

        // 老项目还是数字列 1~5 时（config 没迁移到、或用户手改过）也不能漏判。
        let mut legacy = crate::config::Config::default();
        legacy.tasklist_done = "4".into();
        legacy.tasklist_closed = "5".into();
        assert_eq!(external_done_by("进行中", "4", &legacy), Some("done"));
        assert_eq!(external_done_by("进行中", "5", &legacy), Some("closed"));
    }

    // claim-less 终态列状态同步：只认「在终态列 + 状态还没到终态」。
    #[test]
    fn claimless_stage_fix_only_when_terminal_list_and_stale_state() {
        let cfg = crate::config::Config::default(); // done=已解决 closed=已完成
        // 终态列 + 非终态状态 -> 要改（本 bug 的核心场景：已完成列 + 待回复）。
        assert_eq!(
            claimless_stage_fix(STAGE_WAIT, &cfg.tasklist_closed, &cfg),
            Some("closed")
        );
        assert_eq!(
            claimless_stage_fix(STAGE_DOING, &cfg.tasklist_done, &cfg),
            Some("done")
        );
        // 终态列 + 状态已是终态 -> 不动（幂等）。
        assert_eq!(
            claimless_stage_fix(STAGE_DONE, &cfg.tasklist_done, &cfg),
            None
        );
        // 列5 + 状态卡在「已解决」也要升级（列优先，本 bug 的 claim-less 场景）。
        assert_eq!(
            claimless_stage_fix(STAGE_DONE, &cfg.tasklist_closed, &cfg),
            Some("closed")
        );
        assert_eq!(
            claimless_stage_fix(STAGE_CLOSED, &cfg.tasklist_closed, &cfg),
            None
        );
        // 非终态列 + 非终态状态 -> 不动。
        assert_eq!(
            claimless_stage_fix(STAGE_WAIT, &cfg.tasklist_wait, &cfg),
            None
        );
        assert_eq!(
            claimless_stage_fix(STAGE_TODO, &cfg.tasklist_queue, &cfg),
            None
        );
        // 列为空（数据源没有列维度）也不动——claim-less 必须有明确列才动。
        assert_eq!(claimless_stage_fix(STAGE_WAIT, "", &cfg), None);
    }

    pub(crate) fn tmp_store(tag: &str) -> Store {
        let root = std::env::temp_dir().join(format!("tba-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Store { root }
    }

    #[test]
    fn workspace_key_differs_by_cwd() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::current_dir().ok();
        let a = std::env::temp_dir().join("tba-ws-a");
        let b = std::env::temp_dir().join("tba-ws-b");
        let _ = std::fs::create_dir_all(&a);
        let _ = std::fs::create_dir_all(&b);
        std::env::set_current_dir(&a).unwrap();
        let ka = super::workspace_key();
        std::env::set_current_dir(&b).unwrap();
        let kb = super::workspace_key();
        assert_ne!(ka, kb, "不同 cwd 必须不同 key，否则会误杀别的工作区 sub");
        std::env::set_current_dir(&a).unwrap();
        assert_eq!(ka, super::workspace_key(), "同一 cwd 应稳定");
        if let Some(d) = prev { let _ = std::env::set_current_dir(d); }
        let _ = std::fs::remove_dir_all(&a);
        let _ = std::fs::remove_dir_all(&b);
    }

    // lead_finalize_peers 会走 finish -> Ctx::new（要 token + MCP）。用一个本地
    // 极简 JSON-RPC stub 顶住：initialize / tools/list 给几个必要工具，tools/call
    // 一律回成功。这样测的是真函数，不是重写的判定逻辑。
    pub(crate) fn test_mcp_stub(store: &Store) -> std::net::TcpListener {
        let _ = store;
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let mut cfg = store.load_config();
        cfg.mcp_url = url;
        cfg.access_token = Some("test".into());
        store.save_config(&cfg).unwrap();
        // 工具名用真实 MCP 的规范名，直接写进 tool_overrides 固定住角色，
        // 不依赖自动识别规则（规则会随版本变，测试不该跟着晃）。
        let mut cfg2 = store.load_config();
        for (role, tool) in [
            ("get_project", "project_get"),
            ("list_taskflows", "taskflow_list"),
            ("list_stages", "taskflowstatus_list"),
            ("create_stage", "taskflowstatus_create"),
            ("move_task", "task_update_stage"),
            ("create_task", "task_create"),
            ("update_task", "task_update"),
            ("list_tasks", "task_query"),
            ("get_task", "task_get"),
            ("move_to_list", "task_move_to_list"),
        ] {
            cfg2.tool_overrides
                .insert(role.into(), tool.into());
        }
        store.save_config(&cfg2).unwrap();
        let tools = serde_json::json!([
            {"name":"project_get","description":"get project","inputSchema":{"type":"object","properties":{}}},
            {"name":"taskflow_list","description":"list taskflows","inputSchema":{"type":"object","properties":{}}},
            {"name":"taskflowstatus_list","description":"list task stages","inputSchema":{"type":"object","properties":{}}},
            {"name":"taskflowstatus_create","description":"create task stage","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_create","description":"create task","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_update","description":"update task","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_query","description":"query task","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_get","description":"get task","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_update_stage","description":"move task stage","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_update_parent","description":"update task parent","inputSchema":{"type":"object","properties":{}}},
            {"name":"project-task-list-query","description":"query task lists","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_move_to_list","description":"move task to list","inputSchema":{"type":"object","properties":{}}}
        ]);
        let listener2 = listener.try_clone().unwrap();
        std::thread::spawn(move || {
            for stream in listener2.incoming() {
                let Ok(mut s) = stream else { break };
                // 按 Content-Length 读完整请求体（一次 read 可能只读到半截）。
                let mut raw: Vec<u8> = Vec::new();
                let mut buf = [0u8; 4096];
                let (head_end, body_len) = loop {
                    let n = match s.read(&mut buf) { Ok(0) | Err(_) => break (0, 0), Ok(n) => n };
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..pos]);
                        let len = head.lines()
                            .find_map(|l| l.strip_prefix("Content-Length:").or_else(|| l.strip_prefix("content-length:")))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if raw.len() >= pos + 4 + len { break (pos + 4, len); }
                    }
                };
                if head_end == 0 { continue; }
                let req: serde_json::Value =
                    serde_json::from_slice(&raw[head_end..head_end + body_len]).unwrap_or(serde_json::Value::Null);
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let id = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
                let result = match method {
                    "initialize" => serde_json::json!({"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"stub","version":"0"}}),
                    "tools/list" => serde_json::json!({"tools": tools}),
                    "tools/call" => {
                        let name = req.pointer("/params/name").and_then(|v| v.as_str()).unwrap_or("");
                        let payload = match name {
                            "project_get" => serde_json::json!({"id":"p-test","taskflowId":"tf-test"}),
                            "taskflowstatus_list" => serde_json::json!([
                                {"id":"s-todo","name":"未完成","kind":"start"},
                                {"id":"s-doing","name":"进行中","kind":"unset"},
                                {"id":"s-wait","name":"待回复","kind":"unset"},
                                {"id":"s-done","name":"已解决","kind":"unset"},
                                {"id":"s-closed","name":"已完成","kind":"end"},
                                {"id":"s-skill","name":"skill","kind":"end"},
                                {"id":"s-mem","name":"mem","kind":"end"}
                            ]),
                            "task_create" => {
                                static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                                let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                serde_json::json!({"id": format!("task-stub-{n}")})
                            },
                            "project-task-list-query" => serde_json::json!([
                                {"id":"l-done","name":"已解决"},
                                {"id":"l-closed","name":"已完成"}
                            ]),
                            "task_query" => {
                                let body: serde_json::Value = serde_json::from_slice(&raw[head_end..head_end + body_len]).unwrap_or(serde_json::Value::Null);
                                let tql = body.pointer("/params/arguments/tql").and_then(|v| v.as_str()).unwrap_or("");
                                if tql.contains("isArchived = false") {
                                    serde_json::json!({
                                        "result":[
                                            {"id":"t-claimless-done","name":"无claim已解决","taskflowstatusId":"s-done","stageId":"l-done","created":"2026-11-22T00:00:00Z"},
                                            {"id":"t-known-done","name":"本地有claim","taskflowstatusId":"s-done","stageId":"l-done","created":"2026-11-22T00:00:01Z"},
                                            {"id":"t-claimless-skill","name":"无claim skill","taskflowstatusId":"s-skill","stageId":"l-done","created":"2026-11-22T00:00:02Z"},
                                            {"id":"t-claimless-mem","name":"无claim mem","taskflowstatusId":"s-mem","stageId":"l-done","created":"2026-11-22T00:00:03Z"}
                                        ],
                                        "nextPageToken":""
                                    })
                                } else {
                                    serde_json::json!({"result":[],"nextPageToken":""})
                                }
                            },
                            _ => serde_json::json!({}),
                        };
                        serde_json::json!({"content":[{"type":"text","text":payload.to_string()}]})
                    }
                    _ => serde_json::json!({}),
                };
                let res = serde_json::json!({"jsonrpc":"2.0","id":id,"result":result}).to_string();
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", res.len(), res).as_bytes());
            }
        });
        listener
    }

    // lead_finalize_peers 会走 finish -> Ctx::new（要 token + MCP）。用一个本地
    // 极简 JSON-RPC stub 顶住：initialize / tools/list 给几个必要工具，tools/call
    // 一律回成功。这样测的是真函数，不是重写的判定逻辑。
    pub(crate) fn test_mcp_stub_notes(store: &Store) -> (std::net::TcpListener, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let _ = store;
        use std::io::{Read, Write};
        use std::sync::{Arc, Mutex};
        use std::net::TcpListener;
        let notes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen = notes.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let mut cfg = store.load_config();
        cfg.mcp_url = url;
        cfg.access_token = Some("test".into());
        store.save_config(&cfg).unwrap();
        // 工具名用真实 MCP 的规范名，直接写进 tool_overrides 固定住角色，
        // 不依赖自动识别规则（规则会随版本变，测试不该跟着晃）。
        let mut cfg2 = store.load_config();
        for (role, tool) in [
            ("get_project", "project_get"),
            ("list_taskflows", "taskflow_list"),
            ("list_stages", "taskflowstatus_list"),
            ("create_stage", "taskflowstatus_create"),
            ("move_task", "task_update_stage"),
            ("create_task", "task_create"),
            ("update_task", "task_update"),
            ("list_tasks", "task_query"),
            ("get_task", "task_get"),
            ("move_to_list", "task_move_to_list"),
        ] {
            cfg2.tool_overrides
                .insert(role.into(), tool.into());
        }
        store.save_config(&cfg2).unwrap();
        let tools = serde_json::json!([
            {"name":"project_get","description":"get project","inputSchema":{"type":"object","properties":{}}},
            {"name":"taskflow_list","description":"list taskflows","inputSchema":{"type":"object","properties":{}}},
            {"name":"taskflowstatus_list","description":"list task stages","inputSchema":{"type":"object","properties":{}}},
            {"name":"taskflowstatus_create","description":"create task stage","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_create","description":"create task","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_update","description":"update task","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_query","description":"query task","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_get","description":"get task","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_update_stage","description":"move task stage","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_update_parent","description":"update task parent","inputSchema":{"type":"object","properties":{}}},
            {"name":"project-task-list-query","description":"query task lists","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_move_to_list","description":"move task to list","inputSchema":{"type":"object","properties":{}}}
        ]);
        let listener2 = listener.try_clone().unwrap();
        std::thread::spawn(move || {
            for stream in listener2.incoming() {
                let Ok(mut s) = stream else { break };
                // 按 Content-Length 读完整请求体（一次 read 可能只读到半截）。
                let mut raw: Vec<u8> = Vec::new();
                let mut buf = [0u8; 4096];
                let (head_end, body_len) = loop {
                    let n = match s.read(&mut buf) { Ok(0) | Err(_) => break (0, 0), Ok(n) => n };
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..pos]);
                        let len = head.lines()
                            .find_map(|l| l.strip_prefix("Content-Length:").or_else(|| l.strip_prefix("content-length:")))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if raw.len() >= pos + 4 + len { break (pos + 4, len); }
                    }
                };
                if head_end == 0 { continue; }
                let req: serde_json::Value =
                    serde_json::from_slice(&raw[head_end..head_end + body_len]).unwrap_or(serde_json::Value::Null);
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let id = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
                let result = match method {
                    "initialize" => serde_json::json!({"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"stub","version":"0"}}),
                    "tools/list" => serde_json::json!({"tools": tools}),
                    "tools/call" => {
                        let name = req.pointer("/params/name").and_then(|v| v.as_str()).unwrap_or("");
                        if name == "task_update" {
                            if let Some(note) = req.pointer("/params/arguments/note").and_then(|v| v.as_str()) {
                                seen.lock().unwrap().push(note.to_string());
                            }
                        }
                        let payload = match name {
                            "project_get" => serde_json::json!({"id":"p-test","taskflowId":"tf-test"}),
                            "taskflowstatus_list" => serde_json::json!([
                                {"id":"s-todo","name":"未完成","kind":"start"},
                                {"id":"s-doing","name":"进行中","kind":"unset"},
                                {"id":"s-wait","name":"待回复","kind":"unset"},
                                {"id":"s-done","name":"已解决","kind":"unset"},
                                {"id":"s-closed","name":"已完成","kind":"end"},
                                {"id":"s-skill","name":"skill","kind":"end"},
                                {"id":"s-mem","name":"mem","kind":"end"}
                            ]),
                            "task_create" => {
                                static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                                let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                serde_json::json!({"id": format!("task-stub-{n}")})
                            },
                            "project-task-list-query" => serde_json::json!([
                                {"id":"l-done","name":"已解决"},
                                {"id":"l-closed","name":"已完成"}
                            ]),
                            "task_query" => {
                                let body: serde_json::Value = serde_json::from_slice(&raw[head_end..head_end + body_len]).unwrap_or(serde_json::Value::Null);
                                let tql = body.pointer("/params/arguments/tql").and_then(|v| v.as_str()).unwrap_or("");
                                if tql.contains("isArchived = false") {
                                    serde_json::json!({
                                        "result":[
                                            {"id":"t-claimless-done","name":"无claim已解决","taskflowstatusId":"s-done","stageId":"l-done","created":"2026-11-22T00:00:00Z"},
                                            {"id":"t-known-done","name":"本地有claim","taskflowstatusId":"s-done","stageId":"l-done","created":"2026-11-22T00:00:01Z"},
                                            {"id":"t-claimless-skill","name":"无claim skill","taskflowstatusId":"s-skill","stageId":"l-done","created":"2026-11-22T00:00:02Z"},
                                            {"id":"t-claimless-mem","name":"无claim mem","taskflowstatusId":"s-mem","stageId":"l-done","created":"2026-11-22T00:00:03Z"}
                                        ],
                                        "nextPageToken":""
                                    })
                                } else {
                                    serde_json::json!({"result":[],"nextPageToken":""})
                                }
                            },
                            _ => serde_json::json!({}),
                        };
                        serde_json::json!({"content":[{"type":"text","text":payload.to_string()}]})
                    }
                    _ => serde_json::json!({}),
                };
                let res = serde_json::json!({"jsonrpc":"2.0","id":id,"result":result}).to_string();
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", res.len(), res).as_bytes());
            }
        });
        (listener, notes)
    }


    // 造一条 lead / 子代理 claim。stage 用阶段名（测试里也接受旧 running/waiting/done 字面量）；
    // agent 相同视为同会话，不同视为别的会话。
    pub(crate) fn peer_claim(id: &str, name: &str, stage: &str, agent: &str, hb: &str) -> Claim {
        let stage = match stage {
            "running" | "claimed" => STAGE_DOING,
            "waiting" => STAGE_WAIT,
            "done" => STAGE_DONE,
            "closed" => STAGE_CLOSED,
            other => other,
        };
        Claim {
            claim_id: id.into(),
            task_id: format!("task-{id}"),
            task_name: name.into(),
            project_id: "p-test".into(),
            stage_from: STAGE_DOING.into(),
            stage_to: stage.into(),
            agent: agent.into(),
            cwd: ".".into(),
            created_at: hb.into(),
            updated_at: hb.into(),
            note: String::new(),
            last_note: String::new(),
            heartbeat_at: hb.into(),
            tasklist_from: "2".into(),
            question: String::new(),
        }
    }

    fn set_dsh_session(sid: &str) -> Option<String> {
        let prev = std::env::var("DSH_SESSION_ID").ok();
        std::env::set_var("DSH_SESSION_ID", sid);
        prev
    }
    fn restore_dsh_session(prev: Option<String>) {
        match prev {
            Some(v) => std::env::set_var("DSH_SESSION_ID", v),
            None => std::env::remove_var("DSH_SESSION_ID"),
        }
    }

    // 只切 TBA_AGENT，不动 cwd：给不需要 .tba/project 绑定的测试用，
    // 避免和并行测试抢进程级 cwd（那会让台账/配置读到别人的临时目录）。
    pub(crate) fn lead_test_agent(agent: &str) -> Option<String> {
        let prev = std::env::var("TBA_AGENT").ok();
        std::env::set_var("TBA_AGENT", agent);
        prev
    }
    pub(crate) fn lead_test_agent_restore(prev: Option<String>) {
        match prev {
            Some(v) => std::env::set_var("TBA_AGENT", v),
            None => std::env::remove_var("TBA_AGENT"),
        }
    }

    // 把 cwd 临时切到 store 根，让 lead_start 的 read_project_binding() 读到测试自己的
    // .tba/project（否则会读仓库根的绑定，跟别的测试抢状态）。调用方须持 LEAD_ENV_LOCK。
    pub(crate) fn lead_test_in_dir(store: &Store, agent: &str) -> (Option<String>, Option<std::path::PathBuf>) {
        write_project_binding_at(&store.root, "p-test").unwrap();
        let prev_agent = std::env::var("TBA_AGENT").ok();
        let prev_cwd = std::env::current_dir().ok();
        std::env::set_var("TBA_AGENT", agent);
        std::env::set_current_dir(&store.root).unwrap();
        (prev_agent, prev_cwd)
    }
    pub(crate) fn lead_test_restore(state: (Option<String>, Option<std::path::PathBuf>)) {
        match state.0 {
            Some(v) => std::env::set_var("TBA_AGENT", v),
            None => std::env::remove_var("TBA_AGENT"),
        }
        if let Some(d) = state.1 {
            let _ = std::env::set_current_dir(d);
        }
    }

    // lead 单任务幂等：同会话换标题也复用同一条活动 lead，不新建第二条。
    #[test]
    fn lead_start_reuses_same_session_lead_with_different_title() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("lead-start-reuse-same");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-lead-reuse");

        let first = lead_start(&store, "lead: 标题A").unwrap();
        assert!(!first.existed, "首次该新建");
        let second = lead_start(&store, "lead: 标题B").unwrap();
        assert!(second.existed, "同会话重跑该复用");
        assert_eq!(second.claim.claim_id, first.claim.claim_id);
        assert_eq!(second.claim.task_name, first.claim.task_name, "标题不该漂移");

        let leads = store
            .active_claims()
            .into_iter()
            .filter(|c| c.agent == "s-lead-reuse" && c.task_name.starts_with("lead:"))
            .collect::<Vec<_>>();
        let lead_names: Vec<&str> = leads.iter().map(|c| c.task_name.as_str()).collect();
        assert_eq!(leads.len(), 1, "同会话只能有一条活动 lead: {lead_names:?}");

        lead_test_restore(env);
    }

    // lead report 复用同会话 lead task；汇报不再写备注（bridge 统一维护，最后一行是用量）。
    #[test]
    fn lead_report_reuses_active_lead_task() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("lead-report-task");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-lead-report");
        let lead = lead_start(&store, "lead: 汇报留痕").unwrap().claim;

        let after = lead_report(&store, "阶段性结论：ask/say 都写进 lead task").unwrap();
        assert_eq!(after.claim_id, lead.claim_id, "report 应复用同一条 lead task");
        assert_eq!(after.stage_to, STAGE_DONE, "lead report 走 --done 语义，转已解决");
        let c = store.get_claim(&lead.claim_id).unwrap();
        assert!(!c.last_note.contains("阶段性结论"), "汇报正文不该写进 lead task 备注");
        lead_test_restore(env);
    }

    #[test]
    fn lead_report_creates_lead_task_when_missing() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("lead-report-create");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-lead-auto");

        let c = lead_report(&store, "无 lead 时也要留痕").unwrap();
        let local = store.get_claim(&c.claim_id).unwrap();
        assert!(!local.last_note.contains("无 lead 时也要留痕"), "汇报正文不该写进 lead task 备注");

        lead_test_restore(env);
    }

    // 不同会话各自保留独立 lead：跨会话隔离，不复用同一条。
    #[test]
    fn lead_start_isolated_between_sessions() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("lead-start-isolated");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-lead-a");

        let a = lead_start(&store, "lead: 会话A").unwrap();
        assert!(!a.existed);
        std::env::set_var("TBA_AGENT", "s-lead-b");
        let b = lead_start(&store, "lead: 会话A").unwrap();
        assert!(!b.existed, "别的会话同名标题也该新建自己的 lead");
        assert_ne!(b.claim.claim_id, a.claim.claim_id);

        let count_a = store
            .active_claims()
            .iter()
            .filter(|c| c.agent == "s-lead-a" && c.task_name.starts_with("lead:"))
            .count();
        let count_b = store
            .active_claims()
            .iter()
            .filter(|c| c.agent == "s-lead-b" && c.task_name.starts_with("lead:"))
            .count();
        assert_eq!(count_a, 1);
        assert_eq!(count_b, 1);

        lead_test_restore(env);
    }

    // lead 标题固定用 session_id，不再回落 agent/项目名（用户口径）。
    #[test]
    fn lead_title_uses_session_id_without_agent_fallback() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("lead-title-session");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-not-project-name");
        let prev_sid = std::env::var("DSH_SESSION_ID").ok();
        std::env::set_var("DSH_SESSION_ID", "session-xyz");
        assert_eq!(super::lead_title(), "lead: session-xyz");

        std::env::remove_var("DSH_SESSION_ID");
        assert_eq!(super::lead_title(), "lead: unknown");
        assert!(!super::lead_title().contains("s-not-project-name"));

        match prev_sid {
            Some(v) => std::env::set_var("DSH_SESSION_ID", v),
            None => std::env::remove_var("DSH_SESSION_ID"),
        }
        lead_test_restore(env);
    }

    // lead start 用 session 标题；--done 不动标题，session 原样保留。
    #[test]
    fn lead_start_session_title_unchanged_after_done() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("lead-start-session-title");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-title-session");
        let prev_sid = std::env::var("DSH_SESSION_ID").ok();
        std::env::set_var("DSH_SESSION_ID", "session-title-1");
        let lead = lead_start(&store, &super::lead_title()).unwrap().claim;
        assert_eq!(lead.task_name, "lead: session-title-1");
        let _after = ask(&store, &lead.claim_id, DONE_QUESTION).unwrap();

        match prev_sid {
            Some(v) => std::env::set_var("DSH_SESSION_ID", v),
            None => std::env::remove_var("DSH_SESSION_ID"),
        }
        lead_test_restore(env);
    }


    // lead 状态机：sub 建时=进行中；普通 ask -q=待回复；ask --done=已解决；回1 由收尾链路升级已完成。
    #[test]
    fn lead_state_machine_matches_documented_rule() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("lead-state-machine");
        let _stub = test_mcp_stub(&store);
        let prev_agent = lead_test_agent("s-lead-state");
        let (_, created) = bind_lead_task_id(&store, "p-test").unwrap();
        assert!(created, "首次该新建");
        let lead_claim = find_active_lead(&store, "s-lead-state").unwrap();
        assert_eq!(lead_claim.stage_to, STAGE_DOING, "sub 建的 lead 初始为进行中");
        assert_eq!(lead_claim.stage_to, STAGE_DOING);

        let topic = "lead: 拍板方案".to_string();
        let q = start(&store, "p-test", &topic, "", "s-lead-state").unwrap().claim;
        let asked = ask(&store, &q.claim_id, "3=A 4=B").unwrap();
        assert_eq!(asked.stage_to, STAGE_WAIT, "普通 ask -q 进待回复");
        assert_eq!(asked.stage_to, STAGE_WAIT);

        let done = lead_report(&store, "汇报：改完 A/B").unwrap();
        assert_eq!(done.stage_to, STAGE_DONE, "lead report 走 ask --done，进已解决");
        assert_eq!(done.stage_to, STAGE_DONE);
        // 回 1 升级由 close_claim 验证（同会话子任务联动另有测试）。
        assert_eq!(close_claim(&store, &done.claim_id).unwrap().stage_to, STAGE_CLOSED, "回 1 升级为已完成");
        lead_test_agent_restore(prev_agent);
    }

    // 已完成的 lead 不算 active：同会话可以新建一条新的。
    #[test]
    fn lead_start_creates_after_previous_lead_done() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("lead-start-done-recreate");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let env = lead_test_in_dir(&store, "s-lead-done");

        let mut old = peer_claim("clm-old-lead", "lead: 旧任务", "done", "s-lead-done", &now);
        old.project_id = "p-test".into();
        store.append_claim(&old).unwrap();
        let fresh = lead_start(&store, "lead: 新任务").unwrap();
        assert!(!fresh.existed, "已完成的 lead 不该被复用");
        let active = store
            .active_claims()
            .iter()
            .filter(|c| c.agent == "s-lead-done" && c.task_name.starts_with("lead:"))
            .count();
        assert_eq!(active, 1);

        lead_test_restore(env);
    }

    #[test]
    fn bulk_close_task_ids_skips_queue_and_special_states() {
        use crate::tools::{ListInfo, StageInfo, TaskInfo};
        let lists = vec![
            ListInfo { id: "lq".into(), name: STAGE_TODO.into() },
            ListInfo { id: "ld".into(), name: STAGE_DOING.into() },
            ListInfo { id: "lw".into(), name: STAGE_WAIT.into() },
            ListInfo { id: "lo".into(), name: STAGE_DONE.into() },
            ListInfo { id: "lc".into(), name: STAGE_CLOSED.into() },
        ];
        let stages = vec![
            StageInfo { id: "sd".into(), name: STAGE_DOING.into(), kind: String::new(), pos: String::new() },
            StageInfo { id: "sw".into(), name: STAGE_WAIT.into(), kind: String::new(), pos: String::new() },
            StageInfo { id: "so".into(), name: STAGE_DONE.into(), kind: String::new(), pos: String::new() },
            StageInfo { id: "ss".into(), name: SKILL_STATE.into(), kind: String::new(), pos: String::new() },
        ];
        let task = |id: &str, list: &str, stage: &str| TaskInfo {
            id: id.into(), title: id.into(), content: String::new(), stage_id: stage.into(),
            list_id: list.into(), sfc_id: String::new(), parent_task_id: String::new(),
            created: String::new(), tags: Vec::new(),
        };
        let tasks = vec![
            task("tq", "lq", "sd"),
            task("td", "ld", "sd"),
            task("tw", "lw", "sw"),
            task("to", "lo", "so"),
            task("tc", "lc", "so"),
            task("ts", "ld", "ss"),
        ];
        let got = bulk_close_task_ids(
            &lists, &stages, &tasks,
            &[STAGE_DOING, STAGE_WAIT, STAGE_DONE],
        );
        assert_eq!(got, vec!["td", "tw", "to"]);
    }

    #[test]
    fn done_question_and_mail_use_closed_wording() {
        assert!(DONE_QUESTION.contains("1 = 确认交付"), "标准收尾问题该写 1=确认交付");
        assert!(DONE_QUESTION.contains("已解决，请确认"), "标准收尾问题该以已解决开头");
        assert!(!DONE_QUESTION.contains("已完成，请确认"), "标准收尾问题不该再写已完成，请确认");
        assert!(validate_custom_question("3 = A").is_ok());
        assert!(validate_custom_question("1 = A").unwrap_err().contains("1 = 已完成收尾"));

        let store = tmp_store("mail-done-wording");
        let c = fake_waiting("clm-done-q", "2026-11-22T00:00:00Z");
        let body = mail_body(&store, &c, DONE_QUESTION, "改了 A", "");
        assert!(body.contains("1 = 确认交付"), "邮件正文缺 1=确认交付");
    }

    #[test]
    fn close_claim_maps_active_and_done_states_to_closed() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("close-claim-states");
        let _stub = test_mcp_stub(&store);
        let _env = lead_test_in_dir(&store, "s-close-claim");
        let now = chrono::Local::now().to_rfc3339();

        for (id, initial) in [
            ("clm-run", "running"),
            ("clm-wait", "waiting"),
            ("clm-done", "done"),
        ] {
            store.append_claim(&peer_claim(id, id, initial, "s-close-claim", &now)).unwrap();
            close_claim(&store, id).unwrap();
            assert_eq!(store.get_claim(id).unwrap().stage_to, STAGE_CLOSED, "{id} 回 1 应落 closed");
        }

        lead_test_restore(_env);
    }

    // lead 回 1 才扫远端「已解决」列里本地无 claim 的普通任务；skill/mem 不扫。
    #[test]
    fn lead_finalize_closes_claimless_done_but_skips_skill_mem_and_plain_reply_one() {
        let store = tmp_store("lead-claimless-done");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let session = "s-lead-claimless";
        store.append_claim(&peer_claim("clm-lead", "lead:收尾", "waiting", session, &now)).unwrap();
        // 任务 id 跟 stub 的已解决列任务一致，用于验证「本地有 claim 的不再被 claimless 扫」。
        let mut known = peer_claim("clm-known", "本地有claim", "done", session, &now);
        known.task_id = "t-known-done".into();
        store.append_claim(&known).unwrap();

        let got = lead_finalize_peers(&store, "clm-lead").unwrap();
        assert!(got.iter().any(|s| s == "已完成 claimless: 无claim已解决"), "lead 应收 claimless 已解决: {got:?}");
        assert!(!got.iter().any(|s| s.contains("无claim skill")), "skill 不该被收: {got:?}");
        assert!(!got.iter().any(|s| s.contains("无claim mem")), "mem 不该被收: {got:?}");
        assert!(!got.iter().any(|s| s.contains("claimless: 本地有claim")), "本地已有 claim 的不该重复走 claimless: {got:?}");
        assert_eq!(store.get_claim("clm-known").unwrap().stage_to, STAGE_CLOSED, "本地 done peer 仍由原逻辑收尾");
    }

    #[test]
    fn plain_reply_one_does_not_sweep_claimless_done_tasks() {
        let store = tmp_store("plain-no-claimless-sweep");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let plain = peer_claim("clm-plain", "普通任务", "waiting", "s-plain", &now);
        store.append_claim(&plain).unwrap();
        store.set_agent_tag(&plain.task_id, "agent-5").unwrap();

        let got = lead_finalize_peers(&store, "clm-plain").unwrap();
        assert!(!got.iter().any(|s| s.contains("claimless")), "普通回 1 不该扫 claimless: {got:?}");
        assert!(got.is_empty(), "无同 tag peer 时普通回 1 不动别任务: {got:?}");
    }

    #[test]
    fn lead_finalize_peers_upgrades_done_peer_to_closed() {
        let store = tmp_store("lead-finalize-done-peer");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let a = "s-lead-done-peer";
        store.append_claim(&peer_claim("clm-lead", "lead:收尾", "waiting", a, &now)).unwrap();
        store.append_claim(&peer_claim("clm-done", "已解决子任务", "done", a, &now)).unwrap();

        store.append_claim(&peer_claim("clm-run", "进行中子任务", "running", a, &now)).unwrap();
        store.append_claim(&peer_claim("clm-wait", "待回复子任务", "waiting", a, &now)).unwrap();
        let other = "s-other-session";
        store.append_claim(&peer_claim("clm-other", "别的会话子任务", "done", other, &now)).unwrap();

        let got = lead_finalize_peers(&store, "clm-lead").unwrap();
        assert!(got.iter().any(|s| s == "已完成: 已解决子任务"), "done peer 应升级: {got:?}");
        assert!(got.iter().any(|s| s == "已完成: 进行中子任务"), "running peer 该收尾: {got:?}");
        assert!(got.iter().any(|s| s == "已完成: 待回复子任务"), "waiting peer 该收尾: {got:?}");
        assert_eq!(store.get_claim("clm-done").unwrap().stage_to, STAGE_CLOSED);
        assert_eq!(store.get_claim("clm-run").unwrap().stage_to, STAGE_CLOSED);
        assert_eq!(store.get_claim("clm-wait").unwrap().stage_to, STAGE_CLOSED);
        assert_eq!(store.get_claim("clm-other").unwrap().stage_to, STAGE_DONE, "别会话不该被 lead 收");
    }

    // task new 挂父：按 session_id 定位 lead；绑定文件是权威，claim 台账被清理也不重建。
    #[test]
    fn lead_task_id_for_parent_uses_binding_even_without_claim() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("lead-parent-refresh");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-parent");
        let prev_sid = std::env::var("DSH_SESSION_ID").ok();
        std::env::set_var("DSH_SESSION_ID", "session-parent-refresh");

        let old_id = bind_lead_task_id(&store, "p-test").unwrap().0;
        let old_claim = store.load_claims().into_iter().find(|c| c.task_id == old_id).unwrap();
        store.set_claim_stage(&old_claim.claim_id, STAGE_DONE, "").unwrap();

        // 已解决是进行态（unset），仍可挂子任务，不再重建。
        assert_eq!(lead_task_id_for_parent(&store, "p-test").unwrap(), old_id);
        assert_eq!(cached_lead_task_id(&store, "p-test").as_deref(), Some(old_id.as_str()));

        // claim 台账被清空也不影响绑定：lead_task_id 只读 lead-sessions 映射。
        let claims_path = store.root.join("claims.jsonl");
        std::fs::write(&claims_path, "").unwrap();
        assert_eq!(lead_task_id_for_parent(&store, "p-test").unwrap(), old_id);

        match prev_sid {
            Some(v) => std::env::set_var("DSH_SESSION_ID", v),
            None => std::env::remove_var("DSH_SESSION_ID"),
        }
        lead_test_restore(env);
    }

    // 远端拒 parentTaskId 时本地记下父关系，lead 回 1 仍按父子收尾。
    #[test]
    fn lead_finalize_uses_local_parent_when_remote_has_none() {
        let store = tmp_store("lead-local-parent");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let a = "s-lead-local-parent";
        store.append_claim(&peer_claim("clm-lead", "lead:收尾", "waiting", a, &now)).unwrap();
        let mut child = peer_claim("clm-child", "子任务", "running", "s-other", &now);
        child.task_id = "task-child-local".into();
        store.append_claim(&child).unwrap();
        store.update_task_state("task-child-local", |s| s.parent = "task-clm-lead".into()).unwrap();

        let got = lead_finalize_peers(&store, "clm-lead").unwrap();
        assert!(got.iter().any(|s| s == "已完成: 子任务"), "本地父关系该让 lead 收尾: {got:?}");
        assert_eq!(store.get_claim("clm-child").unwrap().stage_to, STAGE_CLOSED);
    }

    // send_mail=false 的静默提问：照常改状态/写备注/同步字段，只跳过邮件与水位。
    #[test]
    fn ask_with_report_silent_still_moves_stage_and_note() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("ask-silent-no-mail");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-ask-silent");

        let r = start(&store, "p-test", "a1: 静默收尾", "", "s-ask-silent").unwrap();
        let cid = &r.claim.claim_id;
        let c = ask_with_report(&store, cid, DONE_QUESTION, Some("交付报告正文"), None, false).unwrap();
        assert_eq!(c.stage_to, STAGE_DONE, "静默 ask 仍该转已解决");
        assert_eq!(c.last_note, "交付报告正文", "静默 ask 仍该写报告");
        // 没发邮件：不该留下邮件水位。
        assert_eq!(store.task_state(&c.task_id).map(|s| s.uid).unwrap_or(0), 0, "静默 ask 不该记邮件水位");

        lead_test_restore(env);
    }

    // 子代理最终答复回写：用量行必须跟报告一起进任务备注，lead 任务不在此路径写备注。
    #[test]
    fn ask_done_writes_subagent_usage_line_into_note() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("ask-sub-usage-note");
        let (_listener, notes) = test_mcp_stub_notes(&store);
        let env = lead_test_in_dir(&store, "s-sub-usage");
        let r = start(&store, "p-test", "a2: 用量回写", "", "s-sub-usage").unwrap();
        let usage = "用量 3K tok ￥0.0045/0.06积分";
        let c = ask_with_report(&store, &r.claim.claim_id, DONE_QUESTION, Some("交付报告正文"), Some(usage), false).unwrap();
        assert_eq!(c.stage_to, STAGE_DONE);
        let notes = notes.lock().unwrap();
        assert!(notes.iter().any(|n| n == &format!("交付报告正文\n{usage}")), "备注必须含报告+用量: {notes:?}");
        lead_test_restore(env);
    }

    // --done 标准收尾：ask 后标题保持不变；普通 -q 提问也不动标题。
    #[test]
    fn ask_done_keeps_title_unchanged() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("ask-done-fin");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-ask-done");

        let r = start(&store, "p-test", "lead: 内置dsh插件能力", "", "s-ask-done").unwrap();
        let cid = &r.claim.claim_id;
        let after = ask(&store, cid, DONE_QUESTION).unwrap();
        assert_eq!(after.stage_to, STAGE_DONE, "--done 应把任务转到已解决");
        assert_eq!(after.stage_to, STAGE_DONE);

        // 普通 -q 提问的任务标题同样不动。
        let r2 = start(&store, "p-test", "lead: 拍板问题", "", "s-ask-done").unwrap();
        let plain = ask(&store, &r2.claim.claim_id, "请拍板（3=A 4=B）").unwrap();
        assert_eq!(plain.stage_to, STAGE_WAIT, "普通 -q 应保持待回复");
        assert_eq!(plain.stage_to, STAGE_WAIT);

        lead_test_restore(env);
    }

    // 状态流转不能拿普通 task.update 兜底：服务端不收 taskflowstatusId，
    // 旧代码会把 "arguments.taskflowstatusId is not allowed" 当成最终错误抛给用户。
    #[test]
    fn move_task_never_falls_back_to_plain_task_update() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let store = tmp_store("move-task-no-task-update");
        let calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let mut cfg = store.load_config();
        cfg.mcp_url = url;
        cfg.access_token = Some("test".into());
        store.save_config(&cfg).unwrap();
        let mut cfg2 = store.load_config();
        cfg2.tool_overrides.insert("move_task".into(), "task_update_stage".into());
        store.save_config(&cfg2).unwrap();

        let tools = serde_json::json!([
            {"name":"task_update_stage","description":"move stage","inputSchema":{"type":"object","properties":{}}},
            {"name":"teambition.task.update","description":"update task","inputSchema":{"type":"object","properties":{}}}
        ]);
        let seen = calls.clone();
        let listener2 = listener.try_clone().unwrap();
        std::thread::spawn(move || {
            for stream in listener2.incoming() {
                let Ok(mut s) = stream else { break };
                let mut raw: Vec<u8> = Vec::new();
                let mut buf = [0u8; 4096];
                let (head_end, body_len) = loop {
                    let n = match s.read(&mut buf) { Ok(0) | Err(_) => break (0, 0), Ok(n) => n };
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..pos]);
                        let len = head.lines()
                            .find_map(|l| l.strip_prefix("Content-Length:").or_else(|| l.strip_prefix("content-length:")))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if raw.len() >= pos + 4 + len { break (pos + 4, len); }
                    }
                };
                if head_end == 0 { continue; }
                let req: serde_json::Value = serde_json::from_slice(&raw[head_end..head_end + body_len]).unwrap_or(serde_json::Value::Null);
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let id = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
                let result = match method {
                    "initialize" => serde_json::json!({"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"stub","version":"0"}}),
                    "tools/list" => serde_json::json!({"tools": tools}),
                    "tools/call" => {
                        let name = req.pointer("/params/name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        seen.lock().unwrap().push(name.clone());
                        let text = if name == "teambition.task.update" {
                            "arguments.taskflowstatusId is not allowed"
                        } else {
                            "stub status tool temporarily unavailable"
                        };
                        serde_json::json!({"isError": true, "content":[{"type":"text","text": text}]})
                    }
                    _ => serde_json::json!({}),
                };
                let res = serde_json::json!({"jsonrpc":"2.0","id":id,"result":result}).to_string();
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", res.len(), res).as_bytes());
            }
        });

        let mut ctx = Ctx::new(store.clone(), false).unwrap();
        let to = StageInfo { id: "s-done".into(), name: STAGE_DONE.into(), kind: String::new(), pos: String::new() };
        let err = ctx.move_task("t-move", &to).unwrap_err();
        let seen = calls.lock().unwrap();
        assert!(!seen.iter().any(|n| n == "teambition.task.update"), "不该调用普通 task.update: {seen:?}");
        assert!(!err.contains("task.update"), "错误不该来自普通 task.update: {err}");
    }

    // 状态流转不能拿 task.move 兜底：它是「移到另一个项目」，需要 projectId，
    // 旧代码把它列进候选，服务端报 arguments.projectId is required。
    #[test]
    fn move_task_never_falls_back_to_task_move() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let store = tmp_store("move-task-no-task-move");
        let calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let mut cfg = store.load_config();
        cfg.mcp_url = url;
        cfg.access_token = Some("test".into());
        store.save_config(&cfg).unwrap();
        let mut cfg2 = store.load_config();
        cfg2.tool_overrides.insert("move_task".into(), "teambition.task.move".into());
        store.save_config(&cfg2).unwrap();

        let tools = serde_json::json!([
            {"name":"teambition.task.move","description":"move task to another project","inputSchema":{"type":"object","properties":{}}},
            {"name":"teambition.task.update-status","description":"update task status","inputSchema":{"type":"object","properties":{}}}
        ]);
        let seen = calls.clone();
        let listener2 = listener.try_clone().unwrap();
        std::thread::spawn(move || {
            for stream in listener2.incoming() {
                let Ok(mut s) = stream else { break };
                let mut raw: Vec<u8> = Vec::new();
                let mut buf = [0u8; 4096];
                let (head_end, body_len) = loop {
                    let n = match s.read(&mut buf) { Ok(0) | Err(_) => break (0, 0), Ok(n) => n };
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..pos]);
                        let len = head.lines()
                            .find_map(|l| l.strip_prefix("Content-Length:").or_else(|| l.strip_prefix("content-length:")))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if raw.len() >= pos + 4 + len { break (pos + 4, len); }
                    }
                };
                if head_end == 0 { continue; }
                let req: serde_json::Value = serde_json::from_slice(&raw[head_end..head_end + body_len]).unwrap_or(serde_json::Value::Null);
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let id = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
                let result = match method {
                    "initialize" => serde_json::json!({"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"stub","version":"0"}}),
                    "tools/list" => serde_json::json!({"tools": tools}),
                    "tools/call" => {
                        let name = req.pointer("/params/name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        seen.lock().unwrap().push(name.clone());
                        let text = if name == "teambition.task.move" {
                            "arguments.projectId is required"
                        } else {
                            "stub status tool temporarily unavailable"
                        };
                        serde_json::json!({"isError": true, "content":[{"type":"text","text": text}]})
                    }
                    _ => serde_json::json!({}),
                };
                let res = serde_json::json!({"jsonrpc":"2.0","id":id,"result":result}).to_string();
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", res.len(), res).as_bytes());
            }
        });

        let mut ctx = Ctx::new(store.clone(), false).unwrap();
        let to = StageInfo { id: "s-done".into(), name: STAGE_DONE.into(), kind: String::new(), pos: String::new() };
        let err = ctx.move_task("t-move", &to).unwrap_err();
        let seen = calls.lock().unwrap();
        assert!(!seen.iter().any(|n| n.contains("task.move")), "不该调用 task.move（移到另一个项目）: {seen:?}");
        assert!(!err.contains("projectId"), "错误不该来自 task.move 的 projectId: {err}");
    }

    // update-status 不接受 "id" 字段（additionalProperties=false）：
    // 旧第三形状传了 "id": task_id，服务端报 arguments.id is not allowed。
    // 回归：所有实参都不能含 id，且错误不该来自 id 字段。
    #[test]
    fn move_task_args_never_include_id_field() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let store = tmp_store("move-task-no-id-arg");
        let calls: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let mut cfg = store.load_config();
        cfg.mcp_url = url;
        cfg.access_token = Some("test".into());
        store.save_config(&cfg).unwrap();
        let mut cfg2 = store.load_config();
        cfg2.tool_overrides.insert("move_task".into(), "teambition.task.update-status".into());
        store.save_config(&cfg2).unwrap();

        let tools = serde_json::json!([
            {"name":"teambition.task.update-status","description":"update task status","inputSchema":{"type":"object","properties":{}}}
        ]);
        let seen = calls.clone();
        let listener2 = listener.try_clone().unwrap();
        std::thread::spawn(move || {
            for stream in listener2.incoming() {
                let Ok(mut s) = stream else { break };
                let mut raw: Vec<u8> = Vec::new();
                let mut buf = [0u8; 4096];
                let (head_end, body_len) = loop {
                    let n = match s.read(&mut buf) { Ok(0) | Err(_) => break (0, 0), Ok(n) => n };
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..pos]);
                        let len = head.lines()
                            .find_map(|l| l.strip_prefix("Content-Length:").or_else(|| l.strip_prefix("content-length:")))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if raw.len() >= pos + 4 + len { break (pos + 4, len); }
                    }
                };
                if head_end == 0 { continue; }
                let req: serde_json::Value = serde_json::from_slice(&raw[head_end..head_end + body_len]).unwrap_or(serde_json::Value::Null);
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let id = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
                let result = match method {
                    "initialize" => serde_json::json!({"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"stub","version":"0"}}),
                    "tools/list" => serde_json::json!({"tools": tools}),
                    "tools/call" => {
                        let args = req.pointer("/params/arguments").cloned().unwrap_or(serde_json::json!({}));
                        seen.lock().unwrap().push(args);
                        serde_json::json!({"isError": true, "content":[{"type":"text","text":"stub failure"}]})
                    }
                    _ => serde_json::json!({}),
                };
                let res = serde_json::json!({"jsonrpc":"2.0","id":id,"result":result}).to_string();
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", res.len(), res).as_bytes());
            }
        });

        let mut ctx = Ctx::new(store.clone(), false).unwrap();
        let to = StageInfo { id: "s-done".into(), name: STAGE_DONE.into(), kind: String::new(), pos: String::new() };
        let _err = ctx.move_task("t-move", &to).unwrap_err();
        let calls = calls.lock().unwrap();
        assert!(!calls.is_empty(), "至少该调用一次 update-status");
        for (i, args) in calls.iter().enumerate() {
            let obj = args.as_object().unwrap();
            assert!(obj.contains_key("taskId"), "第 {i} 次调用缺 taskId: {args}");
            assert!(!obj.contains_key("id"), "第 {i} 次调用实参不该含 id: {args}");
        }
    }

    // CLI done 一个 lead 任务，会连带把同会话子任务收为已完成（与该任务回 1 一致）。
    #[test]
    fn cli_done_lead_finalizes_peer_and_leaves_other_session() {
        let store = tmp_store("cli-done-lead");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let a = "s-cli-done";
        store.append_claim(&peer_claim("clm-lead", "lead: 收尾测试", "waiting", a, &now)).unwrap();
        store.append_claim(&peer_claim("clm-peer", "子任务甲", "running", a, &now)).unwrap();
        store.append_claim(&peer_claim("clm-other", "别会话任务", "running", "s-other", &now)).unwrap();

        // 跟 Cmd::Done 分支一致：先联动，再 finish 自己。
        finalize_lead_on_cli_done(&store, "clm-lead");
        finish(&store, "clm-lead", STAGE_DONE).unwrap();

        let stage = |id: &str| store.get_claim(id).unwrap().stage_to;
        assert_eq!(stage("clm-peer"), STAGE_CLOSED, "同会话 peer 该被联动收为已完成");
        assert_eq!(stage("clm-other"), STAGE_DOING, "别会话不该被收");
        assert_eq!(stage("clm-lead"), STAGE_DONE, "CLI done 自己仍是已解决");
    }

    // 非 lead 任务 done 不联动（子代理/普通任务行为不变）。
    #[test]
    fn cli_done_non_lead_does_not_finalize() {
        let store = tmp_store("cli-done-non-lead");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let a = "s-cli-done";
        store.append_claim(&peer_claim("clm-plain", "普通任务", "running", a, &now)).unwrap();
        store.append_claim(&peer_claim("clm-peer", "子任务乙", "running", a, &now)).unwrap();

        finalize_lead_on_cli_done(&store, "clm-plain");
        finish(&store, "clm-plain", STAGE_DONE).unwrap();
        assert_eq!(store.get_claim("clm-peer").unwrap().stage_to, STAGE_DOING, "非 lead done 不该联动");
    }

    #[test]
    fn lead_finalize_peers_closes_all_kinds_and_spares_others() {
        let store = tmp_store("lead-finalize-peers");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let old = (chrono::Local::now() - chrono::Duration::hours(2)).to_rfc3339();
        let a = "s-lead";
        store.append_claim(&peer_claim("clm-lead", "lead:收尾", "waiting", a, &now)).unwrap();
        store.append_claim(&peer_claim("clm-run", "执行中子任务", "running", a, &now)).unwrap();
        store.append_claim(&peer_claim("clm-wait", "待回复子任务", "waiting", a, &now)).unwrap();
        store.append_claim(&peer_claim("clm-zombie", "僵尸子任务", "running", a, &old)).unwrap();
        store.append_claim(&peer_claim("clm-other", "别会话任务", "running", "s-other", &old)).unwrap();

        let got = lead_finalize_peers(&store, "clm-lead").unwrap();
        assert!(got.iter().any(|s| s == "已完成: 执行中子任务"), "新鲜 running 应已完成: {got:?}");
        assert!(got.iter().any(|s| s == "已完成: 待回复子任务"), "waiting 应已完成: {got:?}");
        assert!(got.iter().any(|s| s == "已完成: 僵尸子任务"), "僵尸也统一已完成: {got:?}");
        assert!(!got.iter().any(|s| s.contains("别会话任务")), "别会话不该被收: {got:?}");
        assert!(!got.iter().any(|s| s.contains("lead:收尾")), "lead 自己不该被收: {got:?}");

        let stage = |id: &str| store.get_claim(id).unwrap().stage_to;
        assert_eq!(stage("clm-run"), STAGE_CLOSED, "新鲜 running 落已完成");
        assert_eq!(stage("clm-wait"), STAGE_CLOSED, "waiting 落已完成");
        assert_eq!(stage("clm-zombie"), STAGE_CLOSED, "僵尸也落已完成");
        assert_eq!(stage("clm-other"), STAGE_DOING, "别会话保持原样");
        assert_eq!(stage("clm-lead"), STAGE_WAIT, "lead 自己保持原样");
    }

    // 子代理回 1：只收同 agent-N 的进行中/待回复，不碰别的 agent 和 lead。
    #[test]
    fn agent_close_finalizes_only_same_tag() {
        let store = tmp_store("agent-close-finalize");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let a = "s-main";
        let closing = peer_claim("clm-close", "子任务甲", "waiting", a, &now);
        store.append_claim(&closing).unwrap();
        store.set_agent_tag(&closing.task_id, "agent-3").unwrap();
        let peer = peer_claim("clm-peer", "子任务乙", "running", a, &now);
        store.append_claim(&peer).unwrap();
        store.set_agent_tag(&peer.task_id, "agent-3").unwrap();
        let other = peer_claim("clm-other-tag", "别的agent任务", "waiting", a, &now);
        store.append_claim(&other).unwrap();
        store.set_agent_tag(&other.task_id, "agent-5").unwrap();
        let untagged = peer_claim("clm-untagged", "没打tag任务", "running", a, &now);
        store.append_claim(&untagged).unwrap();
        store.append_claim(&peer_claim("clm-lead", "lead:收尾", "waiting", a, &now)).unwrap();

        let got = lead_finalize_peers(&store, "clm-close").unwrap();
        assert!(got.iter().any(|s| s == "已完成: 子任务乙"), "同 agent-3 该被收: {got:?}");
        assert!(!got.iter().any(|s| s.contains("别的agent任务")), "别的 agent 不该被收: {got:?}");
        assert!(!got.iter().any(|s| s.contains("没打tag任务")), "没 tag 的不该被收: {got:?}");
        assert!(!got.iter().any(|s| s.contains("lead:收尾")), "lead 不该被子代理收: {got:?}");
        let stage = |id: &str| store.get_claim(id).unwrap().stage_to;
        assert_eq!(stage("clm-peer"), STAGE_CLOSED, "同 tag 落已完成");
        assert_eq!(stage("clm-other-tag"), STAGE_WAIT, "别 tag 原样");
        assert_eq!(stage("clm-untagged"), STAGE_DOING, "没 tag 原样");
        assert_eq!(stage("clm-close"), STAGE_WAIT, "自己原样（由聚合器 finish）");
    }

    // 直连模式文案（`tba go -off <任务>`）：带上这次要做的事，但**一条 Teambition
    // 流程命令都不出现**——claim/take/ask/wait 在直连下没有意义，留着只会让 agent 照着卡住。
    #[test]
    fn direct_prompt_carries_task_and_drops_teambition_flow() {
        let store = tmp_store("direct");
        let d = TaskDraft {
            title: "把侧栏改窄".to_string(),
            body: "把侧栏改窄".to_string(),
            body_path: String::new(),
        };
        let t = direct_prompt(&store, "p-1", "项目一", &[], Some(&d));
        assert!(t.contains("把侧栏改窄"), "要带上这次的任务: {t}");
        assert!(t.contains("直连模式"), "要说明是直连: {t}");
        assert!(t.contains("不要调用"), "要明确禁止走 Teambition 流程: {t}");
        assert!(t.contains("交互"), "要交代怎么跟用户交流: {t}");

        // 没绑定项目（id 空）也不能写出空的项目 ID 行或半截记忆路径。
        let t2 = direct_prompt(&store, "", "某个目录", &[], None);
        assert!(t2.contains("没接 Teambition"), "{t2}");
        assert!(!t2.contains("项目 ID:"), "空 id 不该输出项目 ID 行: {t2}");
        assert!(!t2.contains("memory --project  "), "空 id 不该拼出半截命令: {t2}");
    }

    // 项目接入文案：不带名字时必须走「先扫候选、用户拍板」，不能又退回「拿目录名直接建」。
    // 也不能把工具名 TBHub 当项目名（这是踩过的坑）。
    #[test]
    fn init_prompt_asks_user_to_pick_name() {
        let store = tmp_store("init-prompt");
        let zh = init_prompt(&store, None);
        assert!(zh.contains("ensure-project --dry-run"), "{zh}");
        assert!(zh.contains("拍板"), "{zh}");
        assert!(zh.contains("不要自己挑"), "{zh}");
        // 不再把工具名当项目名
        assert!(!zh.contains("TBHub 项目接入"), "{zh}");
        assert!(zh.contains("不是项目名"), "{zh}");
        // 不带 --name 直接建的那条老指令必须消失（否则 agent 会照着做）
        assert!(!zh.contains("ensure-project`\n"), "{zh}");

        // 给了名字就固定用它，不再让用户挑
        let named = init_prompt(&store, Some("MarinIME"));
        assert!(named.contains("--name \"MarinIME\""), "{named}");
        assert!(!named.contains("--dry-run"), "{named}");
    }

    // 「复制agent文案(本次任务)」：填了正文就带草稿，标题取首行。
    #[test]
    fn copy_mode_this_task_uses_draft() {
        let store = tmp_store("this");
        let d = draft_for_mode(
            &store,
            "# 验证用的任务标题\n这是正文第二行",
            CopyMode::ThisTask,
        )
        .expect("填了正文就应该有草稿");
        assert_eq!(d.title, "验证用的任务标题");
        assert!(d.body.contains("这是正文第二行"));
        // 正文落盘了，agent 用 --file 引用
        assert!(!d.body_path.is_empty());
        let saved = std::fs::read_to_string(&d.body_path).unwrap();
        assert!(saved.starts_with("# 验证用的任务标题"));
        assert!(saved.contains("这是正文第二行"));
    }

    // 「复制agent文案(领列1任务)」：不管界面里有没有草稿，一律不带。
    // 否则 agent 会新建任务，而不是去队列领，行为跑偏。
    #[test]
    fn copy_mode_queue_drops_draft() {
        let store = tmp_store("queue");
        assert!(
            draft_for_mode(&store, "# 某个残留草稿\n正文", CopyMode::Queue).is_none(),
            "领列1任务 模式必须忽略草稿"
        );
        // 也不该落盘任何文件
        let tasks = store.root.join("tasks");
        let leftovers = std::fs::read_dir(&tasks)
            .map(|rd| rd.count())
            .unwrap_or(0);
        assert_eq!(leftovers, 0, "领列1任务 模式不该写任务正文");
    }

    // 空正文 = 没有草稿，agent 去队列领。
    #[test]
    fn copy_mode_empty_draft_is_none() {
        let store = tmp_store("empty");
        assert!(draft_for_mode(&store, "", CopyMode::ThisTask).is_none());
        assert!(draft_for_mode(&store, "   \n  ", CopyMode::ThisTask).is_none());
    }

    // 两种模式产出的文案必须真的不一样：带草稿的走 start，队列的走 claim。
    #[test]
    fn two_modes_produce_different_prompts() {
        let store = tmp_store("prompts");
        let pid = "p-test";
        let name = "测试项目";
        let skills: Vec<SkillItem> = Vec::new();
        let draft = draft_for_mode(&store, "# 标题一\n正文", CopyMode::ThisTask);
        let p_this = agent_prompt_from(&store, pid, name, &skills, draft.as_ref());
        let p_queue = agent_prompt_from(&store, pid, name, &skills, None);
        assert!(p_this.contains("本次任务"), "ThisTask 版应带本次任务段");
        assert!(p_this.contains("start"), "ThisTask 版应让 agent 跑 start");
        assert!(p_queue.contains("claim"), "Queue 版应让 agent 跑 claim");
        assert_ne!(p_this, p_queue);
    }

    // 中文文案的关键不变量一条都不许丢。
    // 数字回复协议：只有 1 收尾，其余都回列2；0 已废弃，按原文不收尾。
    // 解析必须防歧义——宁可当文本让 agent 读原文，也不猜错（猜错就是收错任务）。
    #[test]
    fn reply_numbers_map_to_actions() {
        // 干净的数字
        assert_eq!(parse_reply("0").0, ReplyAction::Free);
        assert_eq!(parse_reply("1").0, ReplyAction::Closed);
        assert_eq!(parse_reply("2").0, ReplyAction::Summarize);
        assert_eq!(parse_reply("3").0, ReplyAction::Custom(3));
        assert_eq!(parse_reply("9").0, ReplyAction::Custom(9));

        // 数字后面跟标点 / 空白 / 中文：认
        assert_eq!(parse_reply("0.").0, ReplyAction::Free);
        assert_eq!(parse_reply("0 可以了").0, ReplyAction::Free);
        assert_eq!(parse_reply("0可以了").0, ReplyAction::Free);
        assert_eq!(parse_reply("  1  ").0, ReplyAction::Closed);

        // 附言要带出来，但去掉数字前缀；废弃的 0 原文原样保留
        assert_eq!(parse_reply("0 可以了").1, "0 可以了");

        // 邮件唤醒前缀与正文同一行时，整行会被当标记丢弃 → 解析成空。
        // 所以聚合器 dispatch 必须传干净 text，不能传带前缀的 wake。
        assert_eq!(parse_reply("（邮件回复）1").0, ReplyAction::Free);
        assert_eq!(parse_reply("1").0, ReplyAction::Closed);

        // 正文带标点/汉字一律不算动作号：整条原文交回 agent
        assert_eq!(parse_reply("2. 还是报错").1, "2. 还是报错");
        assert_eq!(parse_reply("2. 还是报错").0, ReplyAction::Free);

        // 不认：数字不在开头 / 后面跟字母 / 正文还有数字（有歧义）/ 空
        assert_eq!(parse_reply("好的，0").0, ReplyAction::Free);
        assert_eq!(parse_reply("0abc").0, ReplyAction::Free);
        assert_eq!(parse_reply("1 和 2 都做了").0, ReplyAction::Free);
        assert_eq!(parse_reply("测试中途唤醒1").0, ReplyAction::Free);
        assert_eq!(parse_reply("把那个函数也改一下").0, ReplyAction::Free);
        assert_eq!(parse_reply("").0, ReplyAction::Free);

        // 数字↔动作的对应写进了文案，不能错位
        assert_eq!(ReplyAction::Closed.num(), Some(1));
        assert_eq!(ReplyAction::Summarize.num(), Some(2));
        assert_eq!(ReplyAction::Custom(3).num(), Some(3));
        assert_eq!(ReplyAction::Free.num(), None);
    }

    // 记忆标题的生成与解析必须互逆：写错了会把记忆读丢（或者把普通任务读成记忆）。
    #[test]
    fn memory_title_roundtrip() {
        for sec in MEMORY_SECTIONS {
            let t = memory_title(sec, "看板列用数字 1..5\n第二行不进标题");
            assert!(t.starts_with(sec), "标题必须以节名开头: {t}");
            assert!(t.contains("看板列用数字"), "标题要带摘要: {t}");
            assert!(!t.contains("第二行"), "摘要只取首行: {t}");
            assert_eq!(parse_memory_title(&t).as_deref(), Some(sec));
        }
        // 只有节名、没有摘要也认（用户手建的、或空正文）
        assert_eq!(
            parse_memory_title(MEMORY_SECTION_RULES).as_deref(),
            Some(MEMORY_SECTION_RULES)
        );
        // 用户手动改过摘要：只要节名+分隔符在开头就还认得
        assert_eq!(
            parse_memory_title("踩坑 · 我自己改的摘要").as_deref(),
            Some(MEMORY_SECTION_PITFALLS)
        );
        assert_eq!(
            parse_memory_title("决策：为什么用备注").as_deref(),
            Some(MEMORY_SECTION_DECISIONS)
        );
        // 不是记忆的标题一律不认（宁可漏读，也不能把普通任务当记忆）
        assert_eq!(parse_memory_title("通用能力方案"), None);
        assert_eq!(parse_memory_title("skill"), None);
        assert_eq!(parse_memory_title("踩坑记录"), None);
        assert_eq!(parse_memory_title(""), None);
    }

    // 一条记忆超长时标题要截断，不能把整篇正文塞进标题。
    #[test]
    fn memory_title_is_brief() {
        let long = "很长的结论".repeat(50);
        let t = memory_title(MEMORY_SECTION_PITFALLS, &long);
        // 节名 + 分隔符 + 最多 MEMORY_TITLE_BRIEF 字
        let brief = t
            .strip_prefix(MEMORY_SECTION_PITFALLS)
            .and_then(|r| r.strip_prefix(MEMORY_TITLE_SEP))
            .expect("应该有摘要");
        assert!(brief.chars().count() <= MEMORY_TITLE_BRIEF);
        assert_eq!(parse_memory_title(&t).as_deref(), Some(MEMORY_SECTION_PITFALLS));
    }

    // 开关只影响「读记忆提示」和「项目记忆行」，别的规则一条不能动。
    #[test]
    fn memory_switch_only_toggles_memory_hint() {
        let store = tmp_store("wfmem");
        let cfg = store.load_config();
        let on = workflow_text("tba", "p-1", &cfg, None, None, true);
        let off = workflow_text("tba", "p-1", &cfg, None, None, false);
        assert!(on.contains("memory --project"), "开关开时缺读记忆命令");
        assert!(
            !off.contains("memory --project"),
            "开关关时不该出现记忆命令"
        );
        for rule in ["聚合器", "task_id"] {
            assert!(on.contains(rule), "开关开时缺 {rule}");
            assert!(off.contains(rule), "开关关时缺 {rule}");
        }
        // 开关开时多一句读记忆，必然更长；但不能因此失控
        assert!(on.chars().count() > off.chars().count(), "开关没起作用");
    }

    // 这些是「agent 跑偏」的防线：改 workflow_text(_zh) 时先跑这个测试。
    #[test]
    fn workflow_keeps_key_invariants() {
        let store = tmp_store("wf");
        let cfg = store.load_config();
        let wf = workflow_text("tba", "p-1", &cfg, None, None, false);
        // 闭环命令一个不能少
        for cmd in [
            "task list --project",
            "`tba sub`",
            "用户回 9",
            "lead report --text",
            "tba_dispatch",
            "ask <task_id>",
            "wait <task_id>",
            "done <task_id>",
            "close <task_id>",
            "release <task_id>",
        ] {
            assert!(wf.contains(cmd), "缺命令: {cmd}");
        }
        assert!(!wf.contains("claim --project"), "不该再让 agent 领任务");
        assert!(!wf.contains("take <"), "不该再让 agent 用 take");
        // 五个阶段名一个都不能漏（曾经漏了「未完成」）
        for st in ALL_STAGES {
            assert!(wf.contains(st), "缺阶段名: {st}");
        }
        // ask 不再阻塞等回复，旧退出码语义已退役；改为断言聚合器托管。
        assert!(wf.contains("聚合器"), "缺回复聚合器说明");
        assert!(wf.contains("hello --name"), "缺多会话命名提示");

        // 行为规则：
        let rules: [&[&str]; 4] = [
            &["不许自己改任务状态或看板列"],
            &["不许自编任务"],
            &["不许自己跑 `tba done`", "只有用户能收尾"],
            &["纯文本编号", "ask_user_question", "弹窗", "ask_user", "旧会话", "转待回复"],
        ];
        for group in rules {
            for piece in group {
                assert!(wf.contains(piece), "缺规则片段: {piece}");
            }
        }
    }

    // 带草稿时走 task new 建任务，且不许去队列领。
    #[test]
    fn draft_branch_uses_task_new() {
        let store = tmp_store("wfdraft");
        let cfg = store.load_config();
        let d = draft_for_mode(&store, "# 草稿标题\n正文", CopyMode::ThisTask);
        // 带草稿时走 task new 登记，且不许去队列领。
        let wf = workflow_text("tba", "p-1", &cfg, d.as_ref(), None, false);
        assert!(wf.contains("tba_dispatch({tag:\"aN\",title:\"草稿标题\",brief:"), "该走 tba_dispatch");
        assert!(wf.contains("正文"), "正文该进 brief");
        assert!(!wf.contains("task sub --tag aN"), "不该再用命令行派活");
        assert!(!wf.contains("start --project"), "start 已取消");
        assert!(
            !wf.contains("claim --project") && !wf.contains("take <"),
            "带了草稿就不该让 agent 去队列领"
        );
    }

    // skill 只列名字，不内联全文——文案 token 的最大头必须按需读取。
    #[test]
    fn prompt_lists_skill_names_not_full_content() {
        let store = tmp_store("skillname");
        let pid = "p-1";
        let big = "部署流程要点：".to_string() + &"很长的部署内容。".repeat(200);
        let skills = vec![SkillItem {
            task_id: "t-1".into(),
            name: "部署流程".into(),
            content: big.clone(),
            on: true,
        }];
        let p = agent_prompt_from(&store, pid, "项目一", &skills, None);
        assert!(p.contains("部署流程"), "skill 名字必须出现在文案里");
        assert!(
            p.contains("skill <name> --project"),
            "必须给出按需读取命令 tb skill <名字>"
        );
        assert!(!p.contains(&big), "skill 全文不许内联进文案");
        assert!(!p.contains("很长的部署内容"), "skill 正文片段也不该进文案");
    }

    // 体积回归：skill 再大，文案恒定成本也不能跟着涨。
    #[test]
    fn prompt_with_huge_skill_stays_small() {
        let store = tmp_store("skillsize");
        let pid = "p-1";
        let mut skills: Vec<SkillItem> = Vec::new();
        for i in 0..20 {
            skills.push(SkillItem {
                task_id: format!("t-{i}"),
                name: format!("skill-{i}"),
                content: "x".repeat(5000),
                on: true,
            });
        }
        // 20 个 5000 字 skill 全内联会是 10 万+ 字符；只列名字应在 2 千字符上下。
        let p = agent_prompt_from(&store, pid, "项目一", &skills, None);

        // 实测（20 个 5000 字 skill）：中文 1756 字符 ≈710 token。
        // 预算按实测留一点余量：涨过就说明文案又变长了，要主动确认（用户明确要求「短」）。
        // v0.2.4 加了一行通用能力名单（约 116 字符，含 exe 路径），预算跟着抬一点；
        // v0.2.6 能力从「只列名字」改成「一行一条：名字 + 何时用」（中文约 +156），
        // 只列名字 agent 猜不出用途，等于没写；正文仍然按需读，没有内联。
        // 再涨就说明文案又变长了，要主动确认。
        // v0.2.20 新增内置能力 git-create（索引多一行）：这是预期增长。
        // v0.2.68 内置能力加到 v6（dsh-plugin / cap-author / context-cost，索引多三行），
        // 实测 2769 字符，预算抬到 3000 仍远小于「20 个 skill 全内联」的 10 万+。
        assert!(
            p.chars().count() < 3000,
            "文案体积失控: {} 字符（预算 3000）",
            p.chars().count()
        );
    }

    // 能力索引：一行一条「名字 + 何时用」。
    // 只列名字时 agent 猜不出 gui-notes 是干什么的，等于这条能力不存在；
    // 常驻条目（动手前就得知道的红线）要标出来，其余不许内联正文。
    #[test]
    fn caps_index_carries_why_and_always_mark() {
        let store = tmp_store("capsindex");
        let p = agent_prompt_from(&store, "p1", "项目一", &[], None);
        assert!(p.contains("- shot"), "能力要一行一条: {p}");
        assert!(
            p.contains("看界面/验收 UI"),
            "索引要带「什么时候用」，不能只给名字: {p}"
        );
        let always_line = p
            .lines()
            .find(|l| l.contains("no-console"))
            .expect("no-console 应该在文案里");
        assert!(always_line.contains("【常驻】"), "常驻条目要标出来: {always_line}");
        let shot_line = p.lines().find(|l| l.contains("- shot")).unwrap();
        assert!(!shot_line.contains("【常驻】"), "普通能力不该被标常驻: {shot_line}");
        assert!(!p.contains("## 一条命令"), "正文仍按需读，不许内联");
    }

    // tba refresh：默认只刷自动块，用户手写内容不动；--f 整份覆盖。
    #[test]
    fn refresh_regenerates_auto_blocks_only_by_default() {
        let store = tmp_store("refresh-default");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("生成初始 AGENTS.md");
        let mut s = std::fs::read_to_string(&p).unwrap();
        // 篡改一个自动块里的文案，模拟「和最新 agents.md 有出入」。
        s = s.replace("Fix trivial issues in lead.", "旧版说法。");
        // 塞一段用户手写内容。
        s.push_str("\n\n## 我的笔记\n\n用户手写，不许动。\n");
        std::fs::write(&p, &s).unwrap();

        assert!(refresh_agents_at(&dir, "tba", false).is_some(), "有出入应重写");
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("Fix trivial issues in lead."), "自动块应刷成最新");
        assert!(!out.contains("旧版说法"), "旧文案不该残留");
        assert!(out.contains("用户手写，不许动"), "用户内容不该被覆盖");
        assert_eq!(out.matches(BEGIN_MARK).count(), 1, "合并块不能重复");
        assert_eq!(out.matches("Delegate all to subagents; lead coordinates, closes, reports only.").count(), 1, "刷新后英文块该唯一");
        for mark in LEGACY_MARKS {
            assert_eq!(out.matches(mark).count(), 0, "旧分块标记不该残留: {mark}");
        }
    }

    // 入口块不再包含 tba sub 说明段；状态机/ask 规则仍由简报自带。
    #[test]
    fn entry_file_excludes_lead_delegation_section() {
        let store = tmp_store("entry-lead-single-task");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("生成初始 AGENTS.md");
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(!s.contains("# tba sub 说明"), "入口不该再有 tba sub 说明段: {s}");
        assert!(!s.contains("**lead** 不自己写"), "入口不该再有 lead 派活段: {s}");
        assert!(!s.contains("无 claim 不许派"), "入口不该再有派活规则: {s}");
        assert!(!s.contains("收到用户回复自己判断分派"), "入口不该再有回复分派规则: {s}");
        assert!(s.contains("Delegate all to subagents; lead coordinates, closes, reports only."), "缺 serve_start 简述: {s}");
        assert!(s.contains("Delegate all to subagents"), "缺全派规则: {s}");
        // 三句英文规则必须在 lead/subagent 短协议段里（系统提示词生成器）。
        assert!(s.contains("Fix trivial issues in lead."), "缺英文规则「直接修小 bug」: {s}");
        assert!(s.contains("ask user via `tba ask -q \"...\"`. Start options at 3; 1,2 reserved for system."), "缺英文规则「ask -q 短指令」: {s}");
        assert!(!s.contains("use tba ask <aN>"), "旧的带 aN ask 指令还在: {s}");
        assert!(s.contains("final answer ≤200 chars."), "缺英文规则「lead 结论长度」: {s}");
        assert!(!s.contains("用户回 1=已完成"), "入口不该再有回 1 状态规则: {s}");
        assert!(!s.contains("普通 `ask -q`=待回复"), "入口不该再有 ask 状态规则: {s}");
    }

    // 旧版按 `## ` 收边界会截断 ultracave 块，refresh 一次多一份无标记正文。
    // 脏文件（两份旧风格无标记残留 + 一份最新合并块）refresh 后只该剩自动块里的「中文回复」。
    #[test]
    fn refresh_collapses_unmarked_ultracave_residue() {
        let store = tmp_store("refresh-dedup-ultracave");
        let dir = store.root.clone();
        let clean = ensure_entry_at(&dir, "tba").expect("生成初始 AGENTS.md");
        let full = std::fs::read_to_string(&clean).unwrap();
        // 两份旧版无标记风格正文，模拟历史残留。
        let legacy = "## 默认回复风格：简洁\n\n中文回复。短句优先，能一行说清不写一段。\n代码、命令、路径、API 名、报错原文、数字单位原样保留，不缩写成自造词。\n安全警告、不可逆操作、有两种读法的句子、给用户的选择题 → 用完整句。\n";
        let dirty = format!("{legacy}\n{legacy}\n{full}");
        std::fs::write(&clean, &dirty).unwrap();

        assert!(refresh_agents_at(&dir, "tba", false).is_some(), "脏文件该重写");
        let out = std::fs::read_to_string(&clean).unwrap();
        assert_eq!(out.matches("中文回复").count(), 1, "refresh 后只该留一份「中文回复」: {out}");
        assert!(!out.contains("## 默认回复风格：简洁"), "完整风格段不该残留: {out}");
        assert_eq!(out.matches(BEGIN_MARK).count(), 1, "合并块标记该只有一份");
    }

    #[test]
    fn refresh_force_drops_user_content() {
        let store = tmp_store("refresh-force");
        let dir = store.root.clone();
        let p = dir.join("AGENTS.md");
        std::fs::write(&p, "# 我的旧文件\n手写内容。\n").unwrap();
        assert!(refresh_agents_at(&dir, "tba", true).is_some());
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(!out.contains("手写内容"), "--f 应整份覆盖");
        assert_eq!(out.matches(BEGIN_MARK).count(), 1, "--f 后只该有一个合并块");
        assert!(!out.contains("# tba sub 说明"), "--f 不该再写 sub 说明段");
        assert!(out.contains("中文回复"));
        for mark in LEGACY_MARKS {
            assert_eq!(out.matches(mark).count(), 0, "--f 不该写旧分块标记: {mark}");
        }
    }

    // 版本号全文件只写一次：只在 bootstrap 标记行；合并块不带版本。
    #[test]
    fn version_appears_only_in_bootstrap_marker() {
        let store = tmp_store("single-version");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("生成初始 AGENTS.md");
        let s = std::fs::read_to_string(&p).unwrap();
        let ver = format!("v{ENTRY_VERSION}");
        assert_eq!(s.matches(&ver).count(), 2, "版本号该只在 begin/end 各一次: {s}");
        assert!(s.lines().any(|l| l.trim() == begin_line()), "缺 begin 标记");
        assert!(s.lines().any(|l| l.trim() == end_line()), "缺 end 标记");
        assert_eq!(s.matches(BEGIN_MARK).count(), 1, "begin 该唯一");
        assert_eq!(s.matches(END_MARK).count(), 1, "end 该唯一");
        // 再跑一次：幂等，不追加不重复。
        assert!(ensure_entry_at(&dir, "tba").is_none(), "已是最新不该再写");
    }

    // 新结构：begin/end 各唯一，全部生成文案都在两者之间，手写内容整体在 end 之后逐字保留。
    #[test]
    fn generated_text_wrapped_by_begin_end_and_user_text_after_end() {
        let store = tmp_store("begin-end-wrap");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("生成初始 AGENTS.md");
        let generated = std::fs::read_to_string(&p).unwrap();
        assert!(generated.starts_with(BEGIN_MARK), "begin 该在最前面: {generated}");
        assert_eq!(generated.matches("Delegate all to subagents; lead coordinates, closes, reports only.").count(), 1, "英文块不该重复");
        assert!(generated.contains("tba_dispatch({tag,title,brief})"), "入口块该写原生派活工具");
        assert!(!generated.contains("tba task sub --text"), "入口块不该再有命令行派活");
        let b = generated.find(BEGIN_MARK).expect("缺 begin");
        let e = generated.find(END_MARK).expect("缺 end");
        assert!(b < e, "begin 该在 end 之前");
        assert_eq!(generated.matches(BEGIN_MARK).count(), 1, "begin 应唯一");
        assert_eq!(generated.matches(END_MARK).count(), 1, "end 应唯一");
        let inside = &generated[b..e];
        for text in ["Delegate all to subagents; lead coordinates, closes, reports only.", "中文回复"] {
            assert!(inside.contains(text), "生成文案 {text} 该在 begin/end 内");
        }

        // 手写内容整体放 end 之后，篡改一处生成文案触发刷新，验证手写逐字保留。
        let user = "# 我的项目\n\n## 这个项目是什么\n我自己的说明。\n\n## 编译与部署\n手写编译步骤。\n";
        let stale = format!("{generated}\n{user}").replace("Fix trivial issues in lead.", "旧版说法。");
        std::fs::write(&p, &stale).unwrap();
        assert!(refresh_agents_at(&dir, "tba", false).is_some(), "内容有变化该重写");
        let out = std::fs::read_to_string(&p).unwrap();
        let e2 = out.find(END_MARK).expect("缺 end");
        let after = &out[e2..];
        for line in user.lines() {
            assert!(after.contains(line), "手写行 {line:?} 该整体在 end 之后逐字保留");
        }
        assert_eq!(out.matches(BEGIN_MARK).count(), 1, "重写后 begin 仍唯一");
        assert_eq!(out.matches(END_MARK).count(), 1, "重写后 end 仍唯一");
    }

    // 备份：只在内容真正变化时写 AGENTS.md.tba.bak（覆盖式单份），幂等不写。
    #[test]
    fn refresh_backup_only_when_content_changes() {
        let store = tmp_store("refresh-backup");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("生成初始 AGENTS.md");
        let bak = dir.join("AGENTS.md.tba.bak");
        assert!(!bak.exists(), "首次生成不该写备份");

        // 篡改生成文案 -> refresh 变化 -> 写备份，内容是刷新前的全文。
        let mut s = std::fs::read_to_string(&p).unwrap();
        s = s.replace("Fix trivial issues in lead.", "旧版说法。");
        std::fs::write(&p, &s).unwrap();
        assert!(refresh_agents_at(&dir, "tba", false).is_some());
        assert!(bak.exists(), "内容变化该写备份");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), s, "备份该是刷新前全文");

        // 再 refresh：幂等，不写备份（备份内容不变）。
        let bak_before = std::fs::read_to_string(&bak).unwrap();
        assert!(refresh_agents_at(&dir, "tba", false).is_none(), "当前版本该幂等");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), bak_before, "幂等不该改备份");

        // 再制造一次变化并刷新：备份被覆盖，仍只有一份。
        let mut s2 = std::fs::read_to_string(&p).unwrap();
        s2 = s2.replace("Fix trivial issues in lead.", "旧版说法。");
        std::fs::write(&p, &s2).unwrap();
        assert!(refresh_agents_at(&dir, "tba", false).is_some());
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), s2, "备份该被覆盖为最新一次刷新前内容");
    }

    // 老版本生成的 AGENTS.md：bootstrap 标记带旧版本、三块标记无版本。
    // 必须把 bootstrap 标记行换成当前版本，并重写三块；用户正文保留。
    #[test]
    fn old_bootstrap_version_rewrites_all_blocks() {
        let store = tmp_store("old-bootstrap-version");
        let dir = store.root.clone();
        let p = dir.join("AGENTS.md");
        std::fs::write(
            &p,
            format!(
                "# 用户说明\n\n{BOOTSTRAP_MARK} v0.0.1 由 tba 自动生成，删掉不影响功能 -->\n\
                 旧 bootstrap 正文\n\n\
                 {ENTRY_MARK} 由 tba 自动生成，删掉不影响功能 -->\n## 任务队列入口\n\n旧入口。\n\n\
                 {RULES_MARK} 由 tba 自动生成，删掉不影响功能 -->\n## 编码纪律\n\n旧纪律。\n\n\
                 <!-- tba:ultracave 由 tba 自动生成，删掉不影响功能 -->\n## 默认回复风格：简洁\n\n旧风格。\n"
            ),
        )
        .unwrap();
        assert!(
            ensure_entry_at(&dir, "tba").is_some(),
            "旧版本该触发全量重写"
        );
        let s = std::fs::read_to_string(&p).unwrap();
        let ver = format!("v{ENTRY_VERSION}");
        assert_eq!(s.matches(&ver).count(), 2, "版本号该在 begin/end 各一次");
        assert!(s.lines().any(|l| l.trim() == begin_line()), "begin 该是最新版本");
        assert!(s.lines().any(|l| l.trim() == end_line()), "end 该是最新版本");
        assert_eq!(s.matches(BEGIN_MARK).count(), 1, "老三块该迁移成一个合并块");
        for mark in LEGACY_MARKS {
            assert_eq!(s.matches(mark).count(), 0, "旧分块标记不该残留: {mark}");
        }
        assert!(s.contains("Delegate all to subagents; lead coordinates, closes, reports only."), "入口文案该刷成最新");
        assert!(!s.contains("**lead** 不自己写"), "入口块不该再有旧派活文案");
        assert!(!s.contains("**Lead 瘦身**"), "入口不该再有 Lead 瘦身段: {s}");
        assert!(!s.contains("REPORT=<path>"), "入口不该再有旧 path 回执: {s}");
        assert!(s.contains("中文回复"), "回复风格该刷成最新文案");
        assert!(!s.contains("默认回复风格：简洁"), "完整风格段不该回来");
        assert!(!s.contains("短句优先，能一行说清不写一段。"), "旧风格正文不该回来");
        assert!(!s.contains("stop caveman"), "已删除的 stop caveman 文案不该回来");
        assert!(!s.contains("同一事实不重复"), "已删除的「同一事实不重复」不该回来");
        assert!(s.contains("# 用户说明"), "用户正文不该丢");
        assert!(!s.contains("旧入口"), "旧块正文不该残留");
        assert!(ensure_entry_at(&dir, "tba").is_none(), "已是最新不该反复重写");
    }

    // refresh 靠摘 bootstrap 版本触发全量重写：老版本的三块也要一起刷新。
    #[test]
    fn refresh_with_old_bootstrap_version_rewrites_all_blocks() {
        let store = tmp_store("refresh-old-version");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("生成初始 AGENTS.md");
        let mut s = std::fs::read_to_string(&p).unwrap();
        let ver = format!("v{ENTRY_VERSION}");
        // 模拟磁盘上是旧版本生成的 bootstrap 标记。
        s = s.replace(&format!("{BOOTSTRAP_MARK} {ver}"), &format!("{BOOTSTRAP_MARK} v0.0.1"));
        s = s.replace("Fix trivial issues in lead.", "旧版说法。");
        s.push_str("\n\n## 我的笔记\n\n用户手写，不许动。\n");
        std::fs::write(&p, &s).unwrap();

        assert!(refresh_agents_at(&dir, "tba", false).is_some(), "旧版本该触发刷新");
        let out = std::fs::read_to_string(&p).unwrap();
        assert_eq!(out.matches(&ver).count(), 2, "版本号该在 begin/end 各一次");
        assert!(out.lines().any(|l| l.trim() == begin_line()), "begin 该是最新版本");
        assert!(out.contains("Fix trivial issues in lead.") && !out.contains("旧版说法"), "入口文案该刷成最新");
        assert!(out.contains("用户手写，不许动"), "用户正文不该丢");
        assert_eq!(out.matches(BEGIN_MARK).count(), 1, "合并块不该重复");
        for mark in LEGACY_MARKS {
            assert_eq!(out.matches(mark).count(), 0, "旧分块标记不该残留: {mark}");
        }
    }

    // tba sub 启动时静默刷新的那条纯路径：旧版本 -> 当前版本，且幂等。
    // refresh_agents_at / ensure_entry_at 全程只读写文件、不 print，
    // 所以这里只断言文件结果；静默由实现保证（调用处 let _ = ... 丢弃返回值）。
    #[test]
    fn sub_silent_refresh_updates_old_agents_and_is_idempotent() {
        let store = tmp_store("sub-silent-refresh");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("先生成一份当前版本 AGENTS.md");
        let _ver = format!("v{ENTRY_VERSION}");
        let current = std::fs::read_to_string(&p).unwrap();
        // 把版本标记改旧，模拟另一会话留下的过期文件。
        let old = current
            .replace(&begin_line(), &format!("{BEGIN_MARK} v0.0.1 -->"))
            .replace(&end_line(), &format!("{END_MARK} v0.0.1 -->"));
        std::fs::write(&p, &old).unwrap();

        assert!(
            refresh_agents_at(&dir, "tba", false).is_some(),
            "过期版本该触发重写"
        );
        let refreshed = std::fs::read_to_string(&p).unwrap();
        assert!(
            refreshed.lines().any(|l| l.trim() == begin_line()),
            "刷新后 begin 该是当前版本: {refreshed}"
        );
        assert!(!refreshed.contains("v0.0.1"), "旧版本标记不该残留");

        // 再跑一次：已是当前版本，不该再写文件（返回 None = 幂等）。
        assert!(
            refresh_agents_at(&dir, "tba", false).is_none(),
            "已是当前版本该幂等跳过"
        );
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            refreshed,
            "幂等调用不该改动文件内容"
        );
    }

    // AGENTS.md 入口：三段合成一块，用户自己的内容一个字不动。
    // 重点是「老项目只有入口块时也能被合并块替换」——不能被「已有入口」挡住。
    #[test]
    fn entry_file_adds_rules_without_touching_user_content() {
        let store = tmp_store("entry");
        let dir = store.root.clone();

        // 1) 空目录：一个合并块写进去，两段内容一条不少。
        let p = ensure_entry_at(&dir, "tba").expect("空目录该生成 AGENTS.md");
        let s = std::fs::read_to_string(&p).unwrap();
        assert_eq!(s.matches(BEGIN_MARK).count(), 1, "缺合并块标记");
        for rule in ["Delegate all to subagents; lead coordinates, closes, reports only.", "中文回复"] {
            assert!(s.contains(rule), "合并块缺内容: {rule}");
        }

        // 2) 再跑一次：合并块在，不该再写。
        assert!(
            ensure_entry_at(&dir, "tba").is_none(),
            "合并块已在时不该再写文件"
        );

        // 3) 老项目只有入口块：迁成合并块，旧标记不残留、用户内容不动。
        std::fs::write(
            &p,
            format!("# 用户自己的说明\n\n{ENTRY_MARK} 旧版入口 -->\n## 任务队列入口\n\n旧内容\n"),
        )
        .unwrap();
        assert!(
            ensure_entry_at(&dir, "tba").is_some(),
            "老项目该迁成合并块"
        );
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains("# 用户自己的说明"), "用户内容被动了");
        assert_eq!(s.matches(BEGIN_MARK).count(), 1, "合并块该只有一份");
        for mark in LEGACY_MARKS {
            assert_eq!(s.matches(mark).count(), 0, "旧标记不该残留: {mark}");
        }
        assert!(!s.contains("旧内容"), "旧入口正文不该残留");
    }

    // 入口块已删通用能力名单；带旧名单的老 AGENTS.md 仍应整段重写一次，且不重复追加。
    #[test]
    fn entry_file_refreshes_when_git_create_missing() {
        let store = tmp_store("entry-gitcreate");
        let dir = store.root.clone();
        let p = dir.join("AGENTS.md");

        // 造一份「其它都齐全、唯独通用能力名单是旧的」入口。
        let old = format!(
            "# 用户说明\n\n{ENTRY_MARK} 由 tba 自动生成，删掉不影响功能 -->\n\
             ## 任务队列入口\n\n\
             **工具**：`tba`（项目根的 tba.cmd 等价）。\n\n\
             **交回**：做完两步。`ask -q` 转待回复；`ask --done` 转已解决（回 1 升级已完成）。\n\n\
             **通用能力**（别自己拼脚本）：`doctor` / `git main -m` / `publish` / `shot`。\n\n\
             {RULES_MARK} 由 tba 自动生成，删掉不影响功能 -->\n## 编码纪律\n\n四条。\n"
        );
        std::fs::write(&p, old).unwrap();

        assert!(
            ensure_entry_at(&dir, "tba").is_some(),
            "缺 git create 的老入口必须重写"
        );
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(s.contains("Delegate all to subagents; lead coordinates, closes, reports only."), "入口该刷成新文案");
        assert!(!s.contains("`doctor` / `git main -m`"), "旧通用能力名单不该残留");
        assert!(!s.contains("git create"), "入口不该再有旧 git create 名单");
        assert_eq!(s.matches(BEGIN_MARK).count(), 1, "重写不能重复追加合并块");
        for mark in LEGACY_MARKS {
            assert_eq!(s.matches(mark).count(), 0, "旧分块标记不该残留: {mark}");
        }
        assert!(s.contains("# 用户说明"), "用户自己的内容不能丢");

        // 重写后再跑一次：已经是最新的，不该再写。
        assert!(
            ensure_entry_at(&dir, "tba").is_none(),
            "已是新版就不该反复重写"
        );
    }



    // 子代理简报必须自带「推送只走 tba、别找 token / 别装 gh」红线。
    // 之前简报只列能力索引，子代理照样自己拼 git push、找 token，所以补这条回归。
    #[test]
    fn subagent_brief_forbids_hand_rolled_git_push() {
        let t = subagent_workflow_text("tba", "clm-1");
        assert!(t.contains("tba git main"), "缺提交推送命令: {t}");
        assert!(t.contains("tba git create"), "缺建仓库命令: {t}");
        assert!(t.contains("tba publish"), "缺发版命令: {t}");
        assert!(t.contains("tba cap git-main"), "缺按需读正文指引: {t}");
        // 红线中必须明确点名这几件常被 agent 乱干的事。
        assert!(t.contains("http.extraHeader"), "缺禁临时拼 token header: {t}");
        assert!(t.contains("GH_TOKEN"), "缺禁找 token: {t}");
        assert!(t.contains("gh"), "缺禁装 gh: {t}");
    }

    // 交回不再发 OK aN 回执：结论直接进 final answer（英文 ≤119 字符），不调 send_message。
    #[test]
    fn subagent_brief_uses_final_answer() {
        let t = subagent_workflow_text("tba", "clm-1");
        let rule = "Final answer: ≤119 chars, conclusion only; no send_message. End turn";
        assert!(t.contains(rule), "缺最终答复英文规则: {t}");
        assert!(t.contains("bridge 会把你的最终答复自动写回任务备注并改状态"), "缺 bridge 自动写回规则: {t}");
        assert!(!t.contains("ask <aN> --done --text"), "子代理还在被要求调 ask --done --text: {t}");
        assert!(!t.contains("report 命令"), "report 红线措辞不一致: {t}");
        let line = t.lines().find(|l| l.starts_with("Final answer:")).expect("缺最终答复规则行");
        assert!(line.chars().count() <= 119, "最终答复规则行过长({} 字): {line}", line.chars().count());
        assert!(!t.contains("message:\"OK aN\""), "旧 OK 回执未删: {t}");
        assert!(!t.contains("FAIL aN`"), "旧 FAIL 回执未删: {t}");
        assert!(!t.contains("send_message({{"), "旧 send_message 调用未删: {t}");
        assert!(!t.contains("OK aN <path>"), "旧 path 回执未删: {t}");
        assert!(!t.contains("详情写文件"), "不该再要求写详情文件: {t}");
        assert!(!t.contains("REPORT=<task_id>"), "旧 REPORT 长回执未删: {t}");
        assert!(!t.contains("get status"), "简报不该再让 lead 用 status 取结论: {t}");
    }

    // 派活前先跑 agent-map，按 advice / 相关性分配，英文句必须在简报与入口块里。
    #[test]
    fn dispatch_advice_english_sentence_present() {
        const EN: &str = "Run tba agent-map before dispatch; assign by advice & sub-agent relevance";
        const ENTRY_EN: &str = "Before dispatch, run `tba agent-map` and then call `tba_dispatch({tag,title,brief})` with aN/xx大师 tag by relevance";

        // 子代理简报（派活一步到位 template）
        let store = tmp_store("dispatch-advice-brief");
        let claim = Claim {
            claim_id: "clm-1".into(),
            task_id: "task-1".into(),
            task_name: "测试任务".into(),
            project_id: "p-1".into(),
            stage_from: STAGE_DOING.into(),
            stage_to: STAGE_WAIT.into(),
            agent: "s-test".into(),
            cwd: ".".into(),
            created_at: String::new(),
            updated_at: String::new(),
            note: String::new(),
            last_note: String::new(),
            heartbeat_at: String::new(),
            tasklist_from: "2".into(),
            question: String::new(),
        };
        let brief = subagent_brief(&store, &claim, "", &[]);
        assert!(brief.contains(EN), "子代理简报缺英文派活建议句: {brief}");

        // 生成入口块（lead/subagent 短协议）
        let p = ensure_entry_at(&store.root, "tba").expect("生成 AGENTS.md");
        let entry = std::fs::read_to_string(&p).unwrap();
        assert!(entry.contains(ENTRY_EN), "入口块缺英文派活建议句: {entry}");

        // 开工文案（tba prompt / workflow_text）
        let cfg = store.load_config();
        let wf = workflow_text("tba", "p-1", &cfg, None, None, false);
        assert!(wf.contains(EN), "开工文案缺英文派活建议句: {wf}");
    }

    // 2026-11-17：子代理整读大文件爆上下文 + 项目记忆写错地方，两处预防针都要在简报里。
    #[test]
    fn subagent_brief_warns_big_files_and_memory_command() {
        let t = subagent_workflow_text("tba", "clm-1");
        assert!(
            t.contains("grep") && t.contains("行段"),
            "缺大文件按块读预防针: {t}"
        );
        assert!(
            t.contains("memory --project") && t.contains("--append"),
            "缺正确的项目记忆写入命令: {t}"
        );
        assert!(
            t.contains("note.md") && t.contains("tba mem"),
            "缺点名别写 note.md / 别用 tba mem: {t}"
        );
        assert!(
            t.contains("publish --tag vX.Y.Z") && !t.contains("publish --tag vX.Y.Z --watch"),
            "发版简报还教 --watch: {t}"
        );
    }

    // 开工文案里：读记忆给命令，写记忆也必须给命令，否则 agent 会瞎写本地 note.md。
    #[test]
    fn workflow_text_teaches_how_to_write_project_memory() {
        let cfg = tmp_store("wfmemwrite").load_config();
        let wf = workflow_text("tba", "p-1", &cfg, None, None, true);
        assert!(wf.contains("--append"), "缺项目记忆写入命令: {wf}");
        assert!(wf.contains("note.md"), "缺点名别写 note.md: {wf}");
        assert!(wf.contains("tba mem"), "缺点名 tba mem 只是状态: {wf}");
    }

    // 用户选 3 = 最小方案：子代理自己用 CLI 走待回复交互，主代理只做最终确认。
    #[test]
    fn subagent_brief_uses_cli_ask_and_forbids_dsh_picker() {
        let t = subagent_workflow_text("tba", "clm-1");
        assert!(t.contains("tba ask <aN>"), "缺子代理自 ask 命令: {t}");
        assert!(t.contains("tba reply <aN>"), "缺 reply 命令: {t}");
        assert!(t.contains("tba events <aN>"), "缺 events 命令: {t}");
        assert!(t.contains("ask_user_question"), "缺点名 DSH ask_user_question: {t}");
        assert!(t.contains("弹窗"), "缺 DSH 弹窗ban 理由: {t}");
        assert!(t.contains("ask_user"), "缺点名 MCP ask_user: {t}");
        assert!(t.contains("旧会话"), "缺 MCP 唤醒旧会话理由: {t}");
        assert!(t.contains("转待回复"), "缺 -q 转待回复规则: {t}");
        // 精简文案：禁用那一行必须短（不再复述两段长理由）。
        let ban_line = t.lines().find(|l| l.contains("ask_user_question")).unwrap();
        assert!(ban_line.chars().count() < 120, "禁用行过长({} 字): {ban_line}", ban_line.chars().count());
        assert!(!t.contains("不要自己 ask"), "旧「不要自己 ask」还在: {t}");
        assert!(!t.contains("不自己 ask"), "旧「不自己 ask」还在: {t}");
        assert!(!t.contains("do NOT ask"), "旧「do NOT ask」还在: {t}");
        assert!(t.contains("done / close"), "缺 done/close 边界: {t}");
        assert!(t.contains("ask -q") && t.contains("转待回复"), "缺 -q 转待回复规则: {t}");
        assert!(t.contains("--done") && t.contains("已解决"), "缺 --done 转已解决规则: {t}");
    }

    // 汇报/交回只写备注+改状态：简报/开工文案口径一致；入口块已精简为英文规则。
    #[test]
    fn report_writes_note_and_status_only() {
        let brief = subagent_workflow_text("tba", "clm-1");
        assert!(brief.contains("转待回复"), "子代理简报缺 -q 转待回复: {brief}");
        assert!(brief.contains("--done") && brief.contains("已解决"), "简报缺 --done 转已解决: {brief}");

        let cfg = tmp_store("mail-only-wf").load_config();
        let wf = workflow_text("tba", "p-1", &cfg, None, None, true);
        assert!(wf.contains("转「待回复」"), "开工文案缺 -q 转待回复: {wf}");
        assert!(wf.contains("--done 转「已解决」"), "开工文案缺 --done 转已解决: {wf}");
        assert!(wf.contains("tba ask -q"), "开工文案缺拍板 -q: {wf}");

        let store = tmp_store("mail-only-entry");
        let p = ensure_entry_at(&store.root, "tba").expect("生成入口块");
        let entry = std::fs::read_to_string(&p).unwrap();
        assert!(!entry.contains("只写备注+改状态"), "入口块不该再有旧汇报口径: {entry}");
        assert!(!entry.contains("转待回复"), "入口块不该再有 -q 转待回复长句: {entry}");
        assert!(entry.contains("Delegate all to subagents"), "入口块缺 lead 派活英文句: {entry}");
        assert!(entry.contains("Lead: Delegate all to subagents"), "入口块缺 lead 派活英文句: {entry}");
        assert!(entry.contains("final answer ≤200 chars."), "入口块缺 lead 结论长度句: {entry}");
        assert!(entry.contains("Subagent: system auto-forwards your last answer unless you `send_message` to peers; keep the last answer brief."), "入口块缺 subagent 结论规则: {entry}");
        assert!(!entry.contains("conclusion only, send to lead."), "入口块仍要求 send_message: {entry}");
        assert!(!entry.contains("status <aN>") && !entry.contains("report <aN>"), "入口块仍让 lead 用 status/report 取结论: {entry}");
        assert!(entry.contains("ask user via `tba ask -q \"...\"`. Start options at 3; 1,2 reserved for system."), "入口块缺 ask -q 英文句: {entry}");
        for stale in ["发邮件", "不发邮件", "不寄邮件", "才寄邮件", "发信", "不发信"] { assert!(!entry.contains(stale), "入口块不该出现旧渠道措辞「{stale}」: {entry}"); }
    }

    // 主代理的 ask / reply 规则已从入口块移走，改由简报与系统提示词承载；
    // 入口块不该再重复这些长规则（每派一个子代理就重发一份，重复部分按份计费）。
    #[test]
    fn main_agent_entry_routes_decisions_through_tba_ask() {
        let store = tmp_store("entry-main-ask");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("空目录该生成 AGENTS.md");
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(t.contains("ask user via `tba ask -q \"...\"`. Start options at 3; 1,2 reserved for system."), "入口缺短 ask -q 指令: {t}");
        assert!(!t.contains("tba ask <task_id> -q"), "入口不该再有带 claim 的 ask: {t}");
        assert!(!t.contains("use tba ask <aN>"), "入口不该再有带 aN 的 ask: {t}");
        assert!(!t.contains("自动新建一条 task"), "入口不该再有建 task 说明: {t}");
        assert!(!t.contains("tba reply <task_id>"), "入口不该再有 reply 说明: {t}");
        assert!(!t.contains("tba events --claim"), "入口不该再有 events 说明: {t}");
        assert!(!t.contains("ask_user_question"), "入口不该再有点名禁用 DSH 选择框: {t}");
        assert!(!t.contains("ask_user"), "入口不该再有点名禁用 MCP ask_user: {t}");
        assert!(!t.contains("发邮件"), "入口不该再有 CLI ask 发邮件理由: {t}");
        assert!(!t.contains("不直接在聊天框给选项"), "入口不该再有聊天框给选项说明: {t}");
    }

    // 入口块不再包含派活/打 tag 规则；这些由子代理简报和 shadow 系统提示词承载。
    #[test]
    fn entry_tags_subagent_before_dispatch() {
        let store = tmp_store("entry-tag-dispatch");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("空目录该生成 AGENTS.md");
        let t = std::fs::read_to_string(&p).unwrap();
        assert!(!t.contains("先 tba 建/领任务拿 claim_id"), "入口不该再有先建/领任务: {t}");
        assert!(!t.contains("tba sub <claim_id> --agent-tag agent-N"), "入口不该再有打 tag 命令: {t}");
        assert!(!t.contains("无 claim 不许派"), "入口不该再有派活规则: {t}");
        assert!(!t.contains("由主代理自行决定，不问用户"), "入口不该再有派活不问用户: {t}");
        assert!(!t.contains("派子代理 checklist"), "旧 checklist 未删: {t}");
        assert!(!t.contains("list_agents"), "旧 list_agents 规则未删: {t}");
    }

    // v0.2.51：序号规则必须在入口块里写清，不能只说 agent-N 让主代理猜。
    // v0.2.58：简报 footer 删除，这份回归挪到子代理简报「只留一行指路 + 规则在入口块」上。
    #[test]
    fn subagent_brief_footer_states_agent_number_rule() {
        let store = tmp_store("brief-footer-agentnum");
        let claim = Claim {
            claim_id: "clm-1".into(),
            task_id: "task-1".into(),
            task_name: "测试任务".into(),
            project_id: "p-1".into(),
            stage_from: STAGE_DOING.into(),
            stage_to: STAGE_WAIT.into(),
            agent: "s-test".into(),
            cwd: ".".into(),
            created_at: String::new(),
            updated_at: String::new(),
            note: String::new(),
            last_note: String::new(),
            heartbeat_at: String::new(),
            tasklist_from: "2".into(),
            question: String::new(),
        };
        let t = subagent_brief(&store, &claim, "", &[]);
        assert!(
            t.contains("tba_dispatch({tag,title,brief})") && t.contains("续派同一子代理复用原 tag") && t.contains("bridge 自动激活 subagent"),
            "简报缺一行指路: {t}"
        );
        // 收尾指引整段不许再回来（重复规则 = 每次派活重付一遍）。
        assert!(
            !t.contains("主代理收尾指引") && !t.contains("===== 主代理：收到本简报"),
            "简报又抄了一遍主代理规则: {t}"
        );
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("空目录该生成 AGENTS.md");
        let e = std::fs::read_to_string(&p).unwrap();
        assert!(!e.contains("先 tba 建/领任务拿 claim_id"), "入口不该再有先建/领任务: {e}");
        assert!(!e.contains("无 claim 不许派"), "入口不该再有派活规则: {e}");
        assert!(!e.contains("派子代理 checklist"), "入口仍有旧 checklist: {e}");
    }

    // v0.2.51：主代理收到用户回复后要自己判断「继续当前子代理」还是「新任务派新子代理」。
    #[test]
    fn brief_and_entry_state_reply_dispatch_judgement() {
        let store = tmp_store("reply-dispatch");
        let claim = Claim {
            claim_id: "clm-1".into(),
            task_id: "task-1".into(),
            task_name: "测试任务".into(),
            project_id: "p-1".into(),
            stage_from: STAGE_DOING.into(),
            stage_to: STAGE_WAIT.into(),
            agent: "s-test".into(),
            cwd: ".".into(),
            created_at: String::new(),
            updated_at: String::new(),
            note: String::new(),
            last_note: String::new(),
            heartbeat_at: String::new(),
            tasklist_from: "2".into(),
            question: String::new(),
        };
        let t = subagent_brief(&store, &claim, "", &[]);
        // v0.2.58：分派规则只留在入口块，简报不再复述（见 subagent_brief_footer_states_agent_number_rule）。
        assert!(
            !t.contains("自己判断这条回复"),
            "简报又抄了分派规则: {t}"
        );
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("空目录该生成 AGENTS.md");
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(!s.contains("收到用户回复自己判断分派"), "入口不该再有回复分派规则: {s}");
        assert!(t.contains(LEAD_STATE_RULE), "简报缺 lead 状态机规则: {t}");
    }

    // 入口块已删派活规则；带旧派活文案的老 AGENTS.md 应整段重写一次。
    #[test]
    fn entry_file_refreshes_when_agent_tag_rule_missing() {
        let store = tmp_store("entry-agenttag");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("空目录该生成 AGENTS.md");
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(!s.contains("先 tba 建/领任务拿 claim_id"), "入口不该再有先建/领任务: {s}");
        assert!(!s.contains("tba sub <claim_id> --agent-tag agent-N"), "入口不该再有打 tag 规范: {s}");
        assert!(!s.contains("无 claim 不许派"), "入口不该再有派活规则: {s}");
        assert!(!s.contains("由主代理自行决定，不问用户"), "入口不该再有派活不问用户规则: {s}");
        assert!(!s.contains("派子代理 checklist"), "入口仍有旧 checklist: {s}");

        // 造一份「其它版本条件都在、只有 --agent-tag 但缺新序号规则」的老入口。
        let old = format!(
            "# 用户说明\n\n{ENTRY_MARK} 由 tba 自动生成，删掉不影响功能 -->\n\
             ## 任务队列入口\n\n\
             **工具**：`tba`（项目根的 tba.cmd 等价）。\n\n\
             **交回**：做完两步。`ask` 后 **流转** 到待回复。**通用能力**：`git create`。\n\n\
             1/2 是系统保留号。\n会话窗直接回\ntba serve 的 WatchAggregator 统一托管\n\
             禁用 DSH 的 ask_user_question 选择框/弹窗\n主代理要用户拍板也走\n自动新建一条 task\n\
             派子代理先打 tag：tba sub <claim_id> --agent-tag aN（N 按子代理序号递增，如 a1 / a2）\n\n\
             {RULES_MARK} 由 tba 自动生成，删掉不影响功能 -->\n## 编码纪律\n\n四条。\n"
        );
        std::fs::write(&p, old).unwrap();
        assert!(ensure_entry_at(&dir, "tba").is_some(), "缺新序号规则的老入口必须重写");
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(!s.contains("先 tba 建/领任务拿 claim_id"), "重写后不该再有先建/领任务: {s}");
        assert!(!s.contains("tba sub <claim_id> --agent-tag agent-N"), "重写后不该再有打 tag 规范: {s}");
        assert!(!s.contains("无 claim 不许派"), "重写后不该再有派活规则: {s}");
        assert!(!s.contains("派子代理 checklist"), "重写后仍有旧 checklist: {s}");
        assert_eq!(s.matches(BEGIN_MARK).count(), 1, "重写不能重复追加合并块");
        assert!(s.contains("# 用户说明"), "用户自己的内容不能丢");
        assert!(ensure_entry_at(&dir, "tba").is_none(), "已是新版就不该反复重写");
    }

    // 入口块删掉主代理派活段；带旧派活规则的老 AGENTS.md 应整段重写一次。
    #[test]
    fn entry_file_refreshes_when_lead_delegation_rule_missing() {
        let store = tmp_store("entry-delegation");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("空目录该生成 AGENTS.md");
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(!s.contains("**lead** 不自己写"), "入口不该再有主代理派活规则: {s}");
        assert!(!s.contains("**Lead 瘦身**"), "入口不该再有 Lead 瘦身段: {s}");
        assert!(!s.contains("REPORT=<path>"), "入口不该再有旧 path 回执: {s}");
        assert!(!s.contains("整包派给子代理"), "入口不该再有整包派活: {s}");
        assert!(!s.contains("只保留整合、收尾、拍板、ask"), "入口不该再有职责边界段: {s}");
        assert!(!s.contains("省 token（主代理必读）"), "省 token 长解释未删: {s}");

        // 造一份「其它版本条件都在、只缺主代理派活规则」的老入口。
        let old = format!(
            "# 用户说明\n\n{ENTRY_MARK} 由 tba 自动生成，删掉不影响功能 -->\n\
             ## 任务队列入口\n\n\
             **工具**：`tba`（项目根的 tba.cmd 等价）。\n\n\
             **交回**：做完两步。`ask` 后 **流转** 到待回复。**通用能力**：`git create`。\n\n\
             1/2 是系统保留号。\n会话窗直接回\ntba serve 的 WatchAggregator 统一托管\n\
             禁用 DSH 的 ask_user_question 选择框/弹窗\n主代理要用户拍板也走\n自动新建一条 task\n\
             派子代理先打 tag：tba sub <claim_id> --agent-tag aN（最大序号 +1，不要从 a1 重新开始）\n\
             收到用户回复自己判断分派\n去邮箱回 1\nlead 单任务\n\
             {RULES_MARK} 由 tba 自动生成，删掉不影响功能 -->\n## 编码纪律\n\n四条。\n"
        );
        std::fs::write(&p, old).unwrap();
        assert!(ensure_entry_at(&dir, "tba").is_some(), "缺主代理派活规则的老入口必须重写");
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(!s.contains("**lead** 不自己写"), "重写后不该再有主代理派活规则: {s}");
        assert!(!s.contains("**Lead 瘦身**"), "重写后不该再有 Lead 瘦身段: {s}");
        assert!(!s.contains("REPORT=<path>"), "重写后不该再有旧 path 回执: {s}");
        assert_eq!(s.matches(BEGIN_MARK).count(), 1, "重写不能重复追加合并块");
        assert!(s.contains("# 用户说明"), "用户自己的内容不能丢");
        assert!(ensure_entry_at(&dir, "tba").is_none(), "已是新版就不该反复重写");
    }

    // 入口块已删旧的回 1 / ask 状态段；这些规则改由简报与系统提示词承载。
    #[test]
    fn entry_file_drops_reply_state_rules() {
        let store = tmp_store("entry-reply-one-closed");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("空目录该生成 AGENTS.md");
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(!s.contains("用户回 1=已完成"), "入口不该再有回 1 状态规则: {s}");
        assert!(!s.contains("回 2=tba memory 写进tba的项目记忆"), "入口不该再有回 2 项目记忆: {s}");
        assert!(!s.contains("回3+=agent提供的其他选项"), "入口不该再有回 3+ 选项: {s}");
        assert!(!s.contains("只有用户能 done/close"), "入口不该再有用户独占收尾: {s}");
        assert!(!s.contains("用户收尾 已解决"), "入口仍写回 1 落已解决: {s}");
    }

    #[test]
    fn entry_file_uses_aggregator_and_plain_text_ask() {
        let store = tmp_store("entry-aggregator");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("空目录该生成 AGENTS.md");
        let s = std::fs::read_to_string(&p).unwrap();
        assert!(!s.contains("ask_user_question"), "入口不该再有 DSH 选择框说明: {s}");
        assert!(!s.contains("ask_user"), "入口不该再有 MCP ask_user 说明: {s}");
        assert!(!s.contains("发邮件"), "入口不该再有 CLI ask 发邮件说明: {s}");
        assert!(!s.contains("主代理要用户拍板也走"), "入口不该再有拍板 ask 规则: {s}");
        assert!(!s.contains("自动新建一条 task"), "入口不该再有建 task 说明: {s}");
        for stale in ["spawn detached", "DSH 后台唤醒配方"] {
            assert!(!s.contains(stale), "入口块仍含旧措辞 {stale}: {s}");
        }
        assert!(
            ensure_entry_at(&dir, "tba").is_none(),
            "已是新版就不该反复重写"
        );
    }

    // 三块迁一块：老文件有 entry/rules/ultracave 三个标记，必须清成一个 AGENT_MARK，
    // 三段内容保留，用户正文不动，重复跑不追加。
    #[test]
    fn entry_migrates_three_legacy_blocks_into_one() {
        let store = tmp_store("entry-merge-legacy");
        let dir = store.root.clone();
        let p = dir.join("AGENTS.md");
        std::fs::write(
            &p,
            format!(
                "# 用户说明\n\n\
                 {BOOTSTRAP_MARK} v0.0.1 由 tba 自动生成，删掉不影响功能 -->\n旧 bootstrap 正文\n\n\
                 {ENTRY_MARK} 由 tba 自动生成，删掉不影响功能 -->\n## 任务队列入口\n\n旧入口。\n\n\
                 {RULES_MARK} 由 tba 自动生成，删掉不影响功能 -->\n## 编码纪律\n\n旧纪律。\n\n\
                 <!-- tba:ultracave 由 tba 自动生成，删掉不影响功能 -->\n## 默认回复风格：简洁\n\n旧风格。\n"
            ),
        )
        .unwrap();

        assert!(ensure_entry_at(&dir, "tba").is_some(), "旧三块该触发迁移");
        let s = std::fs::read_to_string(&p).unwrap();
        assert_eq!(s.matches(BEGIN_MARK).count(), 1, "只该有一个合并块标记");
        for mark in LEGACY_MARKS {
            assert_eq!(s.matches(mark).count(), 0, "旧标记不该残留: {mark}");
        }
        for stale in ["旧入口", "旧纪律", "旧风格"] {
            assert!(!s.contains(stale), "旧正文不该残留: {stale}");
        }
        for text in ["Delegate all to subagents; lead coordinates, closes, reports only.", "中文回复"] {
            assert!(s.contains(text), "合并块缺段落: {text}");
        }
        assert!(s.contains("# 用户说明"), "用户正文不该丢");
        assert!(ensure_entry_at(&dir, "tba").is_none(), "重复跑该幂等");
        let s2 = std::fs::read_to_string(&p).unwrap();
        assert_eq!(s2, s, "重复跑不该改文件");
    }

    // 当前版本 + 合并块 => 不重写；再跑两次也一个字不动。
    #[test]
    fn entry_merged_block_is_current_and_idempotent() {
        let store = tmp_store("entry-merged-idempotent");
        let dir = store.root.clone();
        let p = ensure_entry_at(&dir, "tba").expect("空目录该生成 AGENTS.md");
        let before = std::fs::read_to_string(&p).unwrap();
        assert_eq!(before.matches(BEGIN_MARK).count(), 1);
        assert_eq!(before.matches(END_MARK).count(), 1);
        for _ in 0..2 {
            assert!(ensure_entry_at(&dir, "tba").is_none(), "当前版本不该重写");
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), before, "重复跑不该改文件");
    }

    // 旧版无标记 `## 红线` 整段会和当前合并块大面积重复。触发迁移时要剥掉它，
    // 但不能吞掉后面的 `## 详细流程` 及用户正文；已是最新时不碰用户文件。
    #[test]
    fn entry_migration_strips_unmarked_redline_but_keeps_user_sections() {
        let store = tmp_store("entry-unmarked-redline");
        let dir = store.root.clone();
        let p = dir.join("AGENTS.md");
        let user_tail = "## 详细流程\n\n看 `docs/流程图.md`，需要时再读。\n\n## 我的笔记\n\n手写保留。\n";
        // 当前 begin/end 版本文件 => 早退分支，一个字都不改。
        let generated = ensure_entry_at(&dir, "tba").expect("先生成当前版本");
        let current = std::fs::read_to_string(&generated).unwrap();
        assert!(ensure_entry_at(&dir, "tba").is_none(), "当前版本该早退");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), current, "早退分支不该改文件");

        // 老格式（无 begin/end）+ 无标记红线残留 => 走迁移路径。
        let stale = format!(
            "# 用户说明\n\n\
             ## 红线\n\n0. 旧红线一。\n0. 旧红线二。\n\n\
             {user_tail}\
             {AGENT_MARK} 由 tba 自动生成，删掉不影响功能 -->\n## 任务队列入口\n\n当前入口。\n"
        );
        std::fs::write(&p, &stale).unwrap();
        assert!(ensure_entry_at(&dir, "tba").is_some(), "老格式该触发迁移");

        let out = std::fs::read_to_string(&p).unwrap();
        assert!(!out.contains("## 红线"), "旧无标记红线段该整段剥掉: {out}");
        assert!(!out.contains("旧红线一") && !out.contains("旧红线二"), "旧红线正文该剥掉");
        assert!(out.contains(user_tail), "## 详细流程 及后续用户内容该原样保留");
        assert!(out.contains("# 用户说明"), "用户说明不该丢");
        assert_eq!(out.matches(BEGIN_MARK).count(), 1, "agent 合并块该仍只有一块");
        assert!(out.lines().any(|l| l.trim() == begin_line()), "begin 该是最新版本");
    }

    // 造一条台账记录，只关心跟孤儿判定相关的字段。
    fn fake_waiting(claim_id: &str, ask_at: &str) -> Claim {
        Claim {
            claim_id: claim_id.to_string(),
            task_id: format!("task-{claim_id}"),
            task_name: "测试任务".into(),
            project_id: "p-1".into(),
            stage_from: STAGE_DOING.into(),
            stage_to: STAGE_WAIT.into(),
            agent: "s-test".into(),
            cwd: ".".into(),
            created_at: ask_at.to_string(),
            updated_at: ask_at.to_string(),
            note: String::new(),
            last_note: String::new(),
            heartbeat_at: ask_at.to_string(),
            tasklist_from: "2".into(),
            question: "测试问题".into(),
        }
    }


    #[test]
    fn marker_task_mapping_survives_clean_reply_one() {
        let store = tmp_store("marker-map");
        save_marker_task(&store, "task-map", "p-map");
        assert_eq!(load_marker_task(&store, "task-map"), Some("p-map".to_string()));
        let raw = "1";
        assert_eq!(extract_task_url_id(raw), None);
        assert_eq!(parse_reply(raw).0, ReplyAction::Closed);
    }

    #[test]
    fn claimless_task_link_found_in_quoted_mail_body() {
        let raw = "1\nRR\n1729128196@qq.com\n\n---------- 需要你确认 ----------\n\n链接：https://www.teambition.com/task/6b0241069cef4c9feacfefff";
        assert_eq!(
            extract_task_url_id(raw),
            Some("6b0241069cef4c9feacfefff".to_string())
        );
        // 清理后的文本会截断链接，证明 claimless 必须用 raw body。
        assert_eq!(extract_task_url_id(&crate::mail::clean_reply(raw, "[TB clm-x]")), None);
        assert_eq!(parse_reply(&crate::mail::clean_reply(raw, "[TB clm-x]")).0, ReplyAction::Closed);
    }

    // 邮件正文要带本次处理内容：用户在外面收信，光看到「已完成，请确认」判断不了
    // agent 这次干了什么。不带累积的整条任务备注。
    #[test]
    fn mail_body_carries_this_run_note() {
        let store = tmp_store("mail-run-note");
        let c = fake_waiting("clm-1", "2026-10-31T15:00:00+08:00");
        let work = "改了三处：\n1. 改了 A\n2. 改了 B";
        let body = mail_body(&store, &c, "已完成，请确认", work, "");
        assert!(body.contains("本次处理内容"), "缺本次处理内容分区标题");
        assert!(body.contains("改了三处"), "本次正文没进邮件");
        assert!(body.contains("改了 B"), "本次正文后半段被截断了");
        assert!(body.contains(&c.task_id), "缺任务链接");
        assert!(body.contains(&c.task_id), "缺回信标记（应为 task_id）");

        // 本次内容为空 → 退回只发问题，不发一封空信。
        let body = mail_body(&store, &c, "已完成，请确认", "", "");
        assert!(body.contains("已完成，请确认"), "本次内容为空时该退回问题");
        assert!(!body.contains("本次处理内容"), "本次内容为空时不该有空分区");
    }

    // 未完成计数由代码追加到邮件/「待回复」字段底部；0 条不出现，N>=1 才有一行。
    #[test]
    fn mail_body_appends_unfinished_suffix_only_when_present() {
        let store = tmp_store("mail-suffix");
        let c = fake_waiting("clm-suffix", "2026-10-31T15:00:00+08:00");
        let without = mail_body(&store, &c, "已完成，请确认", "改了 A", "");
        assert!(!without.contains("剩余未完成task"), "0 条不该显示计数: {without}");

        let with = mail_body(&store, &c, "已完成，请确认", "改了 A", "剩余未完成task：3");
        assert!(with.ends_with("剩余未完成task：3"), "计数要在邮件末尾一行: {with}");
        assert!(with.contains("请只回一个数字"), "原有回复要求不能被计数挤掉: {with}");
    }

    // 邮件主题/正文要带来源 tag：子代理 claim.task_name 不带 agent-N，tag 在 TaskState。
    // [TB <claim_id>] marker 必须原样保留，收信侧靠它路由。
    #[test]
    fn mail_subject_and_body_carry_agent_tag() {
        let store = tmp_store("mail-tag");
        let c = fake_waiting("clm-tag", "2026-10-31T15:00:00+08:00");
        store.set_agent_tag(&c.task_id, "agent-21").unwrap();
        let subject = mail_subject(&store, &c);
        assert!(subject.contains("agent-21:"), "主题缺 agent tag: {subject}");
        assert!(subject.contains(&format!("[TB {}]", c.task_id)), "主题 marker 要用 task_id: {subject}");
        let body = mail_body(&store, &c, "已完成，请确认", "改了 A", "");
        assert!(body.contains("agent-21"), "正文缺来源 tag");
        assert!(body.contains("来源"), "正文缺来源分区");

        // tag 只从 TaskState 读，note 里的旧文案不影响主题/发件名/正文来源。
        let merged = fake_waiting("clm-merged", "2026-10-31T15:00:00+08:00");
        store.set_agent_tag(&merged.task_id, "agent-2").unwrap();
        let subject = mail_subject(&store, &merged);
        assert!(subject.contains("agent-2:"), "主题该只带 agent tag: {subject}");
        assert!(!subject.contains("由 tba start 新建"), "主题不该带备注后续行: {subject}");
        assert!(!subject.contains("由 tb start 新建"), "主题不该带旧 tb 文案: {subject}");
        assert_eq!(mail_from_name(&store, &merged), Some("agent-2".to_string()), "发件名该只带 tag");
        let merged_body = mail_body(&store, &merged, "已完成，请确认", "改了 A", "");
        assert!(merged_body.contains("\nagent-2\n"), "正文来源该只带 tag: {merged_body}");
        assert!(!merged_body.contains("由 tba start 新建"), "正文来源不该带备注后续行");

        // 非 agent-N 的 tag 一律不当来源。
        store.set_agent_tag(&c.task_id, "由 tba start 新建").unwrap();
        assert_eq!(mail_source_tag(&store, &c), "");

        // 普通任务不带 tag，主题保持原样。
        store.set_agent_tag(&c.task_id, "").unwrap();
        assert_eq!(
            mail_subject(&store, &c),
            format!("[TB {}] 需要你确认：测试任务", c.task_id)
        );
    }

    // 「待回复」字段是手机端唯一的可见副本，值格式错了就是一片空白。
    // text 字段要 [{title: ...}]，清空要 []。
    #[test]
    fn reply_field_json_shape() {
        let v: serde_json::Value =
            serde_json::from_str(&reply_field_json("本轮内容\n第二行")).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["title"], "本轮内容\n第二行");

        assert_eq!(reply_field_json(""), "[]");
        assert_eq!(reply_field_json("  \n "), "[]");
    }

    // 字段要和邮件逐字一致，且长正文、引号、反斜杠不能被 JSON 转义弄坏。
    #[test]
    fn reply_field_mirrors_mail_body_exactly() {
        let store = tmp_store("reply-field-mirror");
        let c = fake_waiting("clm-1", "2026-10-31T15:00:00+08:00");
        let work = format!(
            "改了 {} 处，含 \"引号\" 与 \\ 反斜杠\n{}",
            3,
            "长".repeat(4000)
        );
        let body = mail_body(&store, &c, DONE_QUESTION, &work, "");
        let v: serde_json::Value = serde_json::from_str(&reply_field_json(&body)).unwrap();
        let got = v[0]["title"].as_str().unwrap();
        assert_eq!(got, body, "字段内容与邮件正文不一致");
        assert!(got.contains("1 = 确认交付"), "字段里缺确认选项");
        assert!(got.contains(&c.task_id), "字段里缺任务链接");
        assert!(got.contains("长".repeat(4000).as_str()), "长正文被截断");
    }

    // 全角数字 １ 与邮件落款 RR / 邮箱地址：实测用户回信里带这两样，
    // 旧版会把 １ 判成 Free、把落款带进 feed，导致不收尾且误导 agent。
    #[test]
    fn reply_fullwidth_digit_and_mail_signature() {
        // 半角 1
        let (a, body) = parse_reply("1\nRR\n1729128196@qq.com");
        assert_eq!(a, ReplyAction::Closed);
        assert!(body.trim().is_empty(), "落款不该留在正文: {body:?}");

        // 全角 １
        let (a, body) = parse_reply("１\nRR\n1729128196@qq.com");
        assert_eq!(a, ReplyAction::Closed, "全角 １ 应识别为收尾");
        assert!(body.trim().is_empty(), "全角场景落款不该留在正文: {body:?}");

        // 全角 ２ / ３
        assert_eq!(parse_reply("２").0, ReplyAction::Summarize);
        assert_eq!(parse_reply("３").0, ReplyAction::Custom(3));

        // 落款单独剥离
        let stripped = strip_reply_noise("（邮件回复）\n1\nRR\n1729128196@qq.com");
        assert!(!stripped.contains("RR"));
        assert!(!stripped.contains("1729128196@qq.com"));
        assert!(stripped.contains('1'));

        // 连续多位数字仍跳过，别误判
        assert_eq!(parse_reply("2026").0, ReplyAction::Free);

        // 邮件通道真实格式：tba 用 （邮件回复）\n\n{body} 包一层，
        // body 只写 1 时，strip 掉标记行后恰好是 1 → 收尾
        assert_eq!(parse_reply("（邮件回复）\n\n1").0, ReplyAction::Closed);
        assert_eq!(parse_reply("（邮件回复）\n\n１").0, ReplyAction::Closed);
        // 但正文带了别的字（哪怕只是标点）就不是动作号
        assert_eq!(parse_reply("（邮件回复）\n\n1.").0, ReplyAction::Free);
        assert_eq!(parse_reply("（1）").0, ReplyAction::Free);
        assert_eq!(parse_reply("1.").0, ReplyAction::Free);
        assert_eq!(parse_reply("测试中途唤醒1").0, ReplyAction::Free);
    }

    // sessionId 优先 .session 文件，再回退 env。
    #[test]
    fn wake_session_id_from_session_file_not_env() {
        let tmp = std::env::temp_dir().join(format!("tba-wake-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join("data");
        let waits = root.join("waits");
        std::fs::create_dir_all(&waits).unwrap();
        std::fs::write(waits.join("clm-x.session"), "session-from-file").unwrap();
        let prev_sid = std::env::var("DSH_SESSION_ID").ok();
        std::env::remove_var("DSH_SESSION_ID");
        assert_eq!(wake_session_id(&root, "clm-x").as_deref(), Some("session-from-file"));
        assert_eq!(wake_session_id(&root, "clm-y"), None);
        if let Some(v) = prev_sid { std::env::set_var("DSH_SESSION_ID", v) }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn wake_payload_kind_reply_default_and_fin_skip() {
        let tmp = std::env::temp_dir().join(format!("tba-wake-payload-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join("data");
        let waits = root.join("waits");
        std::fs::create_dir_all(&waits).unwrap();
        std::fs::write(waits.join("clm-p.session"), "sess-p").unwrap();
        let cleaned = strip_reply_noise("离线模式是什么情况？\n第二行不该进摘要");
        let summary = crate::events::summary(&cleaned, 120);
        assert!(summary.contains("离线模式是什么情况"), "text 应是摘要: {summary}");
        assert!(!summary.contains("第二行"), "摘要只取首行: {summary}");
        assert_eq!(wake_session_id(&root, "clm-p").as_deref(), Some("sess-p"));
        assert!(post_wake_request(&root, "clm-p", "1", "fin", "reply", None).is_ok());
        let _ = std::fs::remove_dir_all(&tmp);
    }
    #[test]
    fn lead_usage_note_overwrites_instead_of_appending() {
        let old_note = "上一轮正文\n用量 123K tok ￥0.01/0.14积分";
        let new_content = "用户：新一轮任务\nlead：已办完";
        let got = lead_usage_note_body(new_content, "用量 427K tok ￥0.0154/0.22积分");
        assert_eq!(got, "用户：新一轮任务\nlead：已办完\n用量 427K tok ￥0.0154/0.22积分");
        assert!(!got.contains("上一轮正文"), "旧正文必须整段清掉");
        assert_eq!(
            lead_usage_note_body("本轮会话", "用量 427K tok ￥0.0154/0.22积分"),
            "本轮会话\n用量 427K tok ￥0.0154/0.22积分",
            "note 必须是「会话\n用量」"
        );
        assert_eq!(lead_usage_note_body("正文", "  用量 1K tok ￥0/0积分  "), "正文\n用量 1K tok ￥0/0积分");
        assert_eq!(lead_usage_note_body("正文\n", ""), "正文");
        let _ = old_note;
    }

    #[test]
    fn lead_usage_writes_only_for_bound_lead_claim() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("lead-usage-write");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-usage");
        let now = chrono::Local::now().to_rfc3339();
        let lead = peer_claim("clm-lead-usage", "lead: session-usage", "running", "s-usage", &now);
        store.append_claim(&lead).unwrap();
        let path = lead_session_map_path(&store.root, "s-usage");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, json!({"claim_id": lead.claim_id, "task_id": lead.task_id}).to_string()).unwrap();
        assert!(lead_usage(&store, "s-usage", "用户：新一轮", "用量 1K tok ￥0.0000/0.00积分").unwrap());
        assert!(!lead_usage(&store, "s-not-bound", "用户：新一轮", "用量 1K tok ￥0.0000/0.00积分").unwrap());
        lead_test_restore(env);
    }


    // 远端备注必须整段覆盖为「本轮内容 + 用量」，旧正文不保留。
    #[test]
    fn lead_usage_overwrites_remote_note() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let store = tmp_store("lead-usage-overwrite");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let mut cfg = store.load_config();
        cfg.mcp_url = url;
        cfg.access_token = Some("test".into());
        store.save_config(&cfg).unwrap();
        let mut cfg2 = store.load_config();
        cfg2.tool_overrides.insert("update_task".into(), "task_update".into());
        store.save_config(&cfg2).unwrap();
        let tools = serde_json::json!([
            {"name":"task_update","description":"update task","inputSchema":{"type":"object","properties":{}}}
        ]);
        let notes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen = notes.clone();
        let listener2 = listener.try_clone().unwrap();
        std::thread::spawn(move || {
            for stream in listener2.incoming() {
                let Ok(mut s) = stream else { break };
                let mut raw: Vec<u8> = Vec::new();
                let mut buf = [0u8; 4096];
                let (head_end, body_len) = loop {
                    let n = match s.read(&mut buf) { Ok(0) | Err(_) => break (0, 0), Ok(n) => n };
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..pos]);
                        let len = head.lines()
                            .find_map(|l| l.strip_prefix("Content-Length:").or_else(|| l.strip_prefix("content-length:")))
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if raw.len() >= pos + 4 + len { break (pos + 4, len); }
                    }
                };
                if head_end == 0 { continue; }
                let req: serde_json::Value = serde_json::from_slice(&raw[head_end..head_end + body_len]).unwrap_or(serde_json::Value::Null);
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let id = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
                let name = req.pointer("/params/name").and_then(|v| v.as_str()).unwrap_or("");
                if method == "tools/call" && name == "task_update" {
                    if let Some(note) = req.pointer("/params/arguments/note").and_then(|v| v.as_str()) {
                        seen.lock().unwrap().push(note.to_string());
                    }
                }
                let result = match method {
                    "initialize" => serde_json::json!({"protocolVersion":"2025-03-26","capabilities":{},"serverInfo":{"name":"stub","version":"0"}}),
                    "tools/list" => serde_json::json!({"tools": tools}),
                    _ => serde_json::json!({"content":[{"type":"text","text":"{}"}]}),
                };
                let res = serde_json::json!({"jsonrpc":"2.0","id":id,"result":result}).to_string();
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", res.len(), res).as_bytes());
            }
        });

        let now = chrono::Local::now().to_rfc3339();
        let lead = peer_claim("clm-usage-remote", "lead: session-remote", "running", "s-usage-remote", &now);
        store.append_claim(&lead).unwrap();
        let path = lead_session_map_path(&store.root, "s-usage-remote");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, json!({"claim_id": lead.claim_id, "task_id": lead.task_id}).to_string()).unwrap();

        assert!(lead_usage(&store, "s-usage-remote", "用户：新问题\nold-content", "用量 427K tok ￥0.0154/0.22积分").unwrap());
        let written = notes.lock().unwrap();
        assert_eq!(written.len(), 1, "应该只写一次备注");
        assert_eq!(written[0], "用户：新问题\nold-content\n用量 427K tok ￥0.0154/0.22积分");
        assert!(!written[0].contains("上一轮正文"), "旧备注必须整段清掉");
    }

    #[test]
    fn lead_mirror_helpers_are_conservative() {
        let tmp = std::env::temp_dir().join(format!("tba-lead-mirror-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root = tmp.join("data");
        let _ = std::fs::create_dir_all(&root);
        let store = Store { root: root.clone() };
        assert_eq!(safe_session_file_name("a/b:c?d"), "a_b_c_d");
        assert!(lead_mirror(&store, "missing", "hello").unwrap() == false);
        let _ = std::fs::remove_dir_all(&tmp);
    }


    // ---- task_id 化后的无网络回归 ----

    #[test]
    fn wake_payload_uses_task_id_and_role_not_claim_id() {
        let store = tmp_store("wake-payload-fields");
        let mut c = fake_waiting("t-1", "2026-01-01T00:00:00+08:00");
        c.task_name = "a2: 子任务".into();
        store.append_claim(&c).unwrap();
        let p = wake_payload("sess-1", &store.root, "t-1", "（邮件回复）\n\n1", "reply", "reply", Some("/tmp/x.json"));
        assert_eq!(p["sessionId"], "sess-1");
        assert_eq!(p["taskId"], "t-1");
        assert_eq!(p["role"], "a2");
        assert_eq!(p["dispatchPath"], "/tmp/x.json");
        assert!(p.get("claimId").is_none(), "payload 不该再带 claimId");
        assert_eq!(p["kind"], "reply");
    }

    #[test]
    fn wake_payload_ask_keeps_full_multiline_question() {
        let store = tmp_store("wake-payload-ask-full");
        let q = "已解决，请确认：\n\n1 = 确认\n2 = 继续\n3+ = 有问题";
        let p = wake_payload("sess-1", &store.root, "t-ask", q, "ask", "mortis-task", None);
        assert_eq!(p["text"], strip_reply_noise(q), "ask 的问题整段送达，不能只取首行摘要");
        assert!(p["text"].as_str().unwrap().contains("3+ = 有问题"));
        let r = wake_payload("sess-1", &store.root, "t-reply", q, "reply", "reply", None);
        assert!(r["text"].as_str().unwrap().chars().count() < q.chars().count(),
            "普通回复仍走首行摘要");
    }

    #[test]
    fn wake_payload_carries_ask_by() {
        let store = tmp_store("wake-payload-ask-by");
        let mut c = fake_waiting("t-askby", "2026-01-01T00:00:00+08:00");
        c.task_name = "a3: 子任务".into();
        store.append_claim(&c).unwrap();
        store.update_task_state("t-askby", |s| {
            s.tag = "a3".to_string();
            s.ask_by = "subagent:a3".to_string();
        }).unwrap();
        let p = wake_payload("sess-1", &store.root, "t-askby", "继续", "reply", "reply", None);
        assert_eq!(p["askBy"], "subagent:a3");
    }

    #[test]
    fn dispatch_payload_has_no_brief_body() {
        let p = dispatch_payload("sess-1", " a6 ", "t-1", "测试标题");
        assert_eq!(p["sessionId"], "sess-1");
        assert_eq!(p["tag"], "a6");
        assert_eq!(p["taskId"], "t-1");
        assert_eq!(p["title"], "测试标题");
        assert!(p.get("brief").is_none(), "简报走本地文件，不进 HTTP payload");
    }

    #[test]
    fn wake_session_id_prefers_task_state_over_legacy_file() {
        let store = tmp_store("wake-state-first");
        store.update_task_state("t-1", |s| s.session = "sess-from-state".into()).unwrap();
        let waits = store.root.join("waits");
        std::fs::create_dir_all(&waits).unwrap();
        std::fs::write(waits.join("t-1.session"), "sess-from-file").unwrap();
        assert_eq!(wake_session_id(&store.root, "t-1").as_deref(), Some("sess-from-state"));
    }

    #[test]
    fn mail_subject_marker_uses_task_id() {
        let store = tmp_store("mail-subject-marker");
        let c = fake_waiting("t-1", "2026-01-01T00:00:00+08:00");
        let subject = mail_subject(&store, &c);
        assert!(subject.contains(&format!("[TB {}]", c.task_id)), "marker 应为 task_id: {subject}");
        assert!(!subject.contains(&format!("[TB {}]", c.claim_id)), "marker 不该是内部 claim_id: {subject}");
    }

    #[test]
    fn sweep_is_noop_and_keeps_running_claim() {
        let store = tmp_store("sweep-noop");
        let mut c = fake_waiting("t-1", "2020-01-01T00:00:00+08:00");
        c.stage_to = STAGE_DOING.into();
        c.task_name = "正在干".into();
        store.append_claim(&c).unwrap();
        let out = sweep(&store, true).unwrap();
        assert!(out.is_empty(), "sweep 必须返回空 vec");
        assert_eq!(store.get_claim("t-1").unwrap().stage_to, STAGE_DOING, "sweep 不许回滚 running 任务");
    }

    #[test]
    fn subtask_title_uses_tag_without_double_prefix() {
        assert_eq!(subtask_title("干活", "a1"), "a1: 干活");
        assert_eq!(subtask_title("a2: 干活", "a1"), "a2: 干活");
        assert_eq!(subtask_title("lead: 汇总", "a1"), "lead: 汇总");
        assert_eq!(subtask_title("干活", ""), "干活");
    }

    #[test]
    fn new_lead_clears_task_state_table() {
        let store = tmp_store("lead-clears-state");
        store.update_task_state("old-task", |s| {
            s.session = "old-sess".into();
            s.uid = 42;
        }).unwrap();
        assert_eq!(store.load_task_states().len(), 1);
        clear_stale_task_state(&store);
        assert!(store.load_task_states().is_empty(), "新 lead 应整表清空 task-state");
    }
    // ---- lead 状态/看板列随命令联动（严格按会话绑定的 lead task id）----

    #[derive(Clone)]
    struct BoardState {
        tasks: std::sync::Arc<
            std::sync::Mutex<std::collections::HashMap<String, (String, String)>>,
        >,
        titles: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
        parents: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
        notes: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, String>>>,
    }
    impl BoardState {
        fn pair(&self, id: &str) -> (String, String) {
            self.tasks
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .unwrap_or_else(|| (STAGE_TODO.to_string(), STAGE_TODO.to_string()))
        }
        fn set(&self, id: &str, stage: &str, list: &str) {
            self.tasks
                .lock()
                .unwrap()
                .insert(id.to_string(), (stage.to_string(), list.to_string()));
        }
        fn title(&self, id: &str) -> String {
            self.titles
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .unwrap_or_else(|| format!("task-{id}"))
        }
        fn set_title(&self, id: &str, title: &str) {
            self.titles
                .lock()
                .unwrap()
                .insert(id.to_string(), title.to_string());
        }
        fn parent(&self, id: &str) -> String {
            self.parents
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .unwrap_or_default()
        }
        fn note(&self, id: &str) -> String {
            self.notes
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .unwrap_or_default()
        }
        fn set_note(&self, id: &str, note: &str) {
            self.notes
                .lock()
                .unwrap()
                .insert(id.to_string(), note.to_string());
        }
        fn set_parent(&self, id: &str, parent: &str) {
            self.parents
                .lock()
                .unwrap()
                .insert(id.to_string(), parent.to_string());
        }
        fn count(&self) -> usize {
            self.tasks.lock().unwrap().len()
        }
    }

    fn board_stage_id(name: &str) -> &'static str {
        match name {
            STAGE_TODO => "s-todo",
            STAGE_DOING => "s-doing",
            STAGE_WAIT => "s-wait",
            STAGE_DONE => "s-done",
            STAGE_CLOSED => "s-closed",
            _ => "",
        }
    }
    fn board_stage_name(id: &str) -> String {
        match id {
            "s-todo" => STAGE_TODO,
            "s-doing" => STAGE_DOING,
            "s-wait" => STAGE_WAIT,
            "s-done" => STAGE_DONE,
            "s-closed" => STAGE_CLOSED,
            _ => "",
        }
        .to_string()
    }
    fn board_list_id(name: &str) -> &'static str {
        match name {
            STAGE_TODO => "l-todo",
            STAGE_DOING => "l-doing",
            STAGE_WAIT => "l-wait",
            STAGE_DONE => "l-done",
            STAGE_CLOSED => "l-closed",
            "记忆" => "l-mem",
            _ => "",
        }
    }
    fn board_list_name(id: &str) -> String {
        match id {
            "l-todo" => STAGE_TODO,
            "l-doing" => STAGE_DOING,
            "l-wait" => STAGE_WAIT,
            "l-done" => STAGE_DONE,
            "l-closed" => STAGE_CLOSED,
            "l-mem" => "记忆",
            _ => "",
        }
        .to_string()
    }
    fn board_tql_value(tql: &str, key: &str) -> String {
        let needle = format!("{key} = '");
        tql.find(&needle)
            .and_then(|i| {
                let rest = &tql[i + needle.len()..];
                rest.find('\'').map(|j| rest[..j].to_string())
            })
            .unwrap_or_default()
    }
    // 会记住每个 task 的工作流状态 + 看板列的极简 MCP stub。
    // 断言读的是 stub 状态（远端语义），本地 claim 另断言，两边都要跟上。
    fn test_lead_board_stub(store: &Store) -> (std::net::TcpListener, BoardState) {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let state = BoardState {
            tasks: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            titles: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            parents: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
            notes: std::sync::Arc::new(std::sync::Mutex::new(
                std::collections::HashMap::new(),
            )),
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let mut cfg = store.load_config();
        cfg.mcp_url = url;
        cfg.access_token = Some("test".into());
        store.save_config(&cfg).unwrap();
        let mut cfg2 = store.load_config();
        for (role, tool) in [
            ("get_project", "project_get"),
            ("list_taskflows", "taskflow_list"),
            ("list_stages", "taskflowstatus_list"),
            ("create_stage", "taskflowstatus_create"),
            ("move_task", "task_update_stage"),
            ("create_task", "task_create"),
            ("update_task", "task_update"),
            ("list_tasks", "task_query"),
            ("get_task", "task_get"),
            ("move_to_list", "task_move_to_list"),
        ] {
            cfg2.tool_overrides.insert(role.into(), tool.into());
        }
        store.save_config(&cfg2).unwrap();

        let tools = serde_json::json!([
            {"name":"project_get","description":"get project","inputSchema":{"type":"object","properties":{}}},
            {"name":"taskflow_list","description":"list taskflows","inputSchema":{"type":"object","properties":{}}},
            {"name":"taskflowstatus_list","description":"list stages","inputSchema":{"type":"object","properties":{}}},
            {"name":"taskflowstatus_create","description":"create stage","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_create","description":"create task","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_update","description":"update task","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_query","description":"query tasks","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_get","description":"get task","inputSchema":{"type":"object","properties":{"taskId":{"type":"string"}}}},
            {"name":"task_update_stage","description":"move stage","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_update_parent","description":"update parent","inputSchema":{"type":"object","properties":{}}},
            {"name":"project-task-list-query","description":"query lists","inputSchema":{"type":"object","properties":{}}},
            {"name":"task_move_to_list","description":"move list","inputSchema":{"type":"object","properties":{}}}
        ]);

        let listener2 = listener.try_clone().unwrap();
        let board = state.clone();
        std::thread::spawn(move || {
            let get_s = |v: &serde_json::Value, keys: &[&str]| -> String {
                keys.iter()
                    .find_map(|k| v.get(*k).and_then(|x| x.as_str()))
                    .unwrap_or("")
                    .to_string()
            };
            for stream in listener2.incoming() {
                let Ok(mut s) = stream else { break };
                let mut raw: Vec<u8> = Vec::new();
                let mut buf = [0u8; 4096];
                let (head_end, body_len) = loop {
                    let n = match s.read(&mut buf) {
                        Ok(0) | Err(_) => break (0, 0),
                        Ok(n) => n,
                    };
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..pos]);
                        let len = head
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("Content-Length:")
                                    .or_else(|| l.strip_prefix("content-length:"))
                            })
                            .and_then(|v| v.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        if raw.len() >= pos + 4 + len {
                            break (pos + 4, len);
                        }
                    }
                };
                if head_end == 0 {
                    continue;
                }
                let req: serde_json::Value =
                    serde_json::from_slice(&raw[head_end..head_end + body_len])
                        .unwrap_or(serde_json::Value::Null);
                let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let id = req.get("id").cloned().unwrap_or(serde_json::Value::Null);
                let args = req
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or(serde_json::json!({}));
                let name = req.pointer("/params/name").and_then(|v| v.as_str()).unwrap_or("");
                let row = |task_id: &str| -> serde_json::Value {
                    let (stage, list) = board.pair(task_id);
                    let title = board.title(task_id);
                    serde_json::json!({
                        "id": task_id,
                        "name": title,
                        "tfsId": board_stage_id(&stage),
                        "stageId": board_list_id(&list),
                        "projectId": "p-test",
                        "created": "2026-11-25T00:00:00Z"
                    })
                };
                let payload = match method {
                    "initialize" => serde_json::json!({
                        "protocolVersion":"2025-03-26",
                        "capabilities":{},
                        "serverInfo":{"name":"stub","version":"0"}
                    }),
                    "tools/list" => serde_json::json!({"tools": tools}),
                    "tools/call" => match name {
                        "project_get" => serde_json::json!({"id":"p-test","taskflowId":"tf-test"}),
                        "taskflowstatus_list" => serde_json::json!([
                            {"id":"s-todo","name":"未完成","kind":"start"},
                            {"id":"s-doing","name":"进行中","kind":"unset"},
                            {"id":"s-wait","name":"待回复","kind":"unset"},
                            {"id":"s-done","name":"已解决","kind":"unset"},
                            {"id":"s-closed","name":"已完成","kind":"end"},
                            {"id":"s-skill","name":"skill","kind":"end"},
                            {"id":"s-mem","name":"mem","kind":"end"}
                        ]),
                        "task_create" => {
                            static N: std::sync::atomic::AtomicU64 =
                                std::sync::atomic::AtomicU64::new(0);
                            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let task_id = format!("task-board-{n}");
                            let title = get_s(&args, &["content", "name", "title"]);
                            let parent = get_s(&args, &["parentTaskId"]);
                            board.set(&task_id, STAGE_TODO, STAGE_TODO);
                            board.set_title(&task_id, &title);
                            if !parent.is_empty() { board.set_parent(&task_id, &parent); }
                            serde_json::json!({"id": task_id})
                        }
                        "project-task-list-query" => serde_json::json!([
                            {"id":"l-todo","name":"未完成"},
                            {"id":"l-doing","name":"进行中"},
                            {"id":"l-wait","name":"待回复"},
                            {"id":"l-done","name":"已解决"},
                            {"id":"l-closed","name":"已完成"},
                            {"id":"l-mem","name":"记忆"}
                        ]),
                        "task_query" => {
                            let tql = get_s(&args, &["tql"]);
                            let snapshot = board.tasks.lock().unwrap().clone();
                            let ids: Vec<String> = if tql.contains("id = '") {
                                let want = board_tql_value(&tql, "id");
                                snapshot.keys().filter(|k| ***k == want).cloned().collect()
                            } else if tql.contains("taskflowstatusId = '") {
                                let want = board_tql_value(&tql, "taskflowstatusId");
                                snapshot
                                    .iter()
                                    .filter(|(_, pair)| board_stage_id(&pair.0) == want)
                                    .map(|(k, _)| k.clone())
                                    .collect()
                            } else if tql.contains("isArchived = false") {
                                snapshot.keys().cloned().collect()
                            } else {
                                Vec::new()
                            };
                            let rows: Vec<serde_json::Value> =
                                ids.iter().map(|task_id| row(task_id)).collect();
                            serde_json::json!({"result": rows, "nextPageToken": ""})
                        }
                        "task_get" => {
                            let task_id = get_s(&args, &["taskId", "id"]);
                            row(&task_id)
                        }
                        "task_update" => {
                            let task_id = get_s(&args, &["taskId", "id"]);
                            let content = get_s(&args, &["content", "name", "title"]);
                            let note = get_s(&args, &["note"]);
                            if !task_id.is_empty() && !content.is_empty() {
                                board.set_title(&task_id, &content);
                            }
                            if !task_id.is_empty() && !note.is_empty() {
                                board.set_note(&task_id, &note);
                            }
                            serde_json::json!({})
                        }
                        "task_update_parent" => {
                            let task_id = get_s(&args, &["taskId", "id"]);
                            let target = get_s(&args, &["targetId", "parentTaskId"]);
                            if !task_id.is_empty() && !target.is_empty() {
                                board.set_parent(&task_id, &target);
                            }
                            serde_json::json!({})
                        }
                        "task_update_stage" => {
                            let task_id = get_s(&args, &["taskId", "id"]);
                            let stage_id = get_s(&args, &["taskflowstatusId", "tfsId", "stageId"]);
                            let named = get_s(&args, &["tfsName", "stageName", "name"]);
                            let to = if named.is_empty() {
                                board_stage_name(&stage_id)
                            } else {
                                named
                            };
                            if !task_id.is_empty() && !to.is_empty() {
                                let (_, list) = board.pair(&task_id);
                                board.set(&task_id, &to, &list);
                            }
                            serde_json::json!({})
                        }
                        "task_move_to_list" => {
                            let task_id = get_s(&args, &["taskId", "id"]);
                            let list_id = get_s(&args, &["taskListId", "stageId"]);
                            let named = get_s(&args, &["stageName", "name"]);
                            let to = if named.is_empty() {
                                board_list_name(&list_id)
                            } else {
                                named
                            };
                            if !task_id.is_empty() && !to.is_empty() {
                                let (stage, _) = board.pair(&task_id);
                                board.set(&task_id, &stage, &to);
                            }
                            serde_json::json!({})
                        }
                        _ => serde_json::json!({}),
                    },
                    _ => serde_json::json!({}),
                };
                // tools/list / initialize 直接回 payload；只有 tools/call 包 MCP content。
                let result = if method == "tools/call" {
                    serde_json::json!({"content":[{"type":"text","text":payload.to_string()}]})
                } else {
                    payload
                };
                let res = serde_json::json!({
                    "jsonrpc":"2.0",
                    "id": id,
                    "result": result
                })
                .to_string();
                let _ = s.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        res.len(),
                        res
                    )
                    .as_bytes(),
                );
            }
        });
        (listener, state)
    }
    // 造一条已收尾（阶段/看板列都在「已完成」）的会话 lead，外加一条不该被动到的别的任务。
    fn closed_lead_board(
        name: &str,
        agent: &str,
    ) -> (
        Store,
        std::net::TcpListener,
        BoardState,
        String,
        (Option<String>, Option<std::path::PathBuf>),
    ) {
        let store = tmp_store(name);
        let (listener, board) = test_lead_board_stub(&store);
        let env = lead_test_in_dir(&store, agent);
        let (lead_id, _) = bind_lead_task_id(&store, "p-test").unwrap();
        let lead = store
            .load_claims()
            .into_iter()
            .find(|c| c.task_id == lead_id)
            .unwrap();
        close_claim(&store, &lead.claim_id).unwrap();
        assert_eq!(
            board.pair(&lead_id),
            (STAGE_CLOSED.to_string(), STAGE_CLOSED.to_string()),
            "前置条件：lead 已在「已完成」列"
        );
        let now = chrono::Local::now().to_rfc3339();
        let peer = peer_claim("clm-board-peer", "a1: 别的任务", "running", agent, &now);
        board.set(&peer.task_id, STAGE_DOING, STAGE_DOING);
        store.append_claim(&peer).unwrap();
        (store, listener, board, lead_id, env)
    }

    #[test]
    fn lead_board_follows_ask_from_closed_lead() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (store, _listener, board, lead_id, env) =
            closed_lead_board("lead-board-ask", "s-board-ask");
        let claim = store
            .load_claims()
            .into_iter()
            .find(|c| c.task_id == lead_id)
            .unwrap();

        ask(&store, &claim.claim_id, "3=A 4=B").unwrap();

        assert_eq!(store.get_claim(&claim.claim_id).unwrap().stage_to, STAGE_WAIT);
        assert_eq!(
            board.pair(&lead_id),
            (STAGE_WAIT.to_string(), STAGE_WAIT.to_string()),
            "ask 应把绑定的 lead 拉回「待回复」+ 列「待回复」"
        );
        assert_eq!(
            board.pair("task-clm-board-peer"),
            (STAGE_DOING.to_string(), STAGE_DOING.to_string()),
            "不该动别的任务"
        );
        lead_test_restore(env);
    }

    #[test]
    fn lead_board_follows_report_from_closed_lead() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (store, _listener, board, lead_id, env) =
            closed_lead_board("lead-board-report", "s-board-report");

        let done = lead_report(&store, "汇报：只改绑定的 lead").unwrap();

        assert_eq!(done.task_id, lead_id, "report 必须复用绑定的 lead，不另建任务");
        assert_eq!(store.get_claim(&done.claim_id).unwrap().stage_to, STAGE_DONE);
        assert_eq!(
            board.pair(&lead_id),
            (STAGE_DONE.to_string(), STAGE_DONE.to_string()),
            "lead report 应把绑定的 lead 拉到「已解决」+ 列「已解决」"
        );
        assert_eq!(
            board.pair("task-clm-board-peer"),
            (STAGE_DOING.to_string(), STAGE_DOING.to_string()),
            "不该动别的任务"
        );
        lead_test_restore(env);
    }

    #[test]
    fn lead_board_follows_task_new_from_closed_lead() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (store, _listener, board, lead_id, env) =
            closed_lead_board("lead-board-tasknew", "s-board-tasknew");

        task_new(&store, "p-test", "派一条子任务", "简报正文", "a1").unwrap();

        let lead = store
            .load_claims()
            .into_iter()
            .find(|c| c.task_id == lead_id)
            .unwrap();
        assert_eq!(lead.stage_to, STAGE_DOING);
        assert_eq!(
            board.pair(&lead_id),
            (STAGE_DOING.to_string(), STAGE_DOING.to_string()),
            "task new 应把绑定的 lead 拉回「进行中」+ 列「进行中」"
        );
        assert_eq!(
            board.pair("task-clm-board-peer"),
            (STAGE_DOING.to_string(), STAGE_DOING.to_string()),
            "不该动别的任务"
        );
        lead_test_restore(env);
    }

    #[test]
    fn normalize_session_id_ignores_optional_prefix() {
        assert_eq!(normalize_session_id(" session-abc "), "abc");
        assert_eq!(normalize_session_id("abc"), "abc");
        assert_eq!(normalize_session_id("session-"), "");
        assert_eq!(normalize_session_id("  "), "");
    }

    // 同会话（一边带 session- 前缀、一边不带）继续复用旧 task_id。
    #[test]
    fn task_new_reuses_tag_for_same_session() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("tasknew-reuse-same-session");
        let _listener = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-tasknew-reuse");
        let prev_sid = set_dsh_session("session-same-tasknew");

        store.set_tag_binding("a1", "task-old-same", "same-tasknew", "p-test").unwrap();
        let r = task_new(&store, "p-test", "同一子代理继续", "简报正文", "a1").unwrap();
        assert_eq!(r.task_id, "task-old-same", "同会话应复用旧 task_id");
        let b = store.tag_binding("a1").unwrap();
        assert_eq!(b.task_id, "task-old-same");

        restore_dsh_session(prev_sid);
        lead_test_restore(env);
    }

    // 旧 tag 绑在别的 session：照样沿用同一 task_id（同 tag 不产重复子任务），
    // 别的会话用过 a1 不占用本会话 a1：必须新建任务并写本会话绑定。
    #[test]
    fn task_new_does_not_reuse_other_session_tag() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("tasknew-reuse-cross-session");
        let (listener, board) = test_lead_board_stub(&store);
        let env = lead_test_in_dir(&store, "s-tasknew-reuse-cross");
        let prev_sid = set_dsh_session("session-current-reuse");
        let (lead_id, _) = bind_lead_task_id(&store, "p-test").unwrap();

        // 模拟旧会话遗留：a1 已绑任务且挂在旧 lead 下，brief 也是旧内容。
        board.set("task-stale-other", STAGE_DONE, STAGE_DONE);
        board.set_parent("task-stale-other", "lead-old");
        write_local_brief("task-stale-other", "旧简报正文").unwrap();
        store.set_tag_binding("a1", "task-stale-other", "old-session", "p-test").unwrap();
        let before = board.count();

        let r = task_new(&store, "p-test", "续派同一子代理", "新简报正文", "a1").unwrap();

        assert_ne!(r.task_id, "task-stale-other", "不能跨会话复用同一 aN");
        assert_eq!(board.count(), before + 1, "本会话应新建自己的子任务");
        assert_eq!(board.parent(&r.task_id), lead_id, "新任务挂在当前会话 lead 下");
        let b = store.tag_binding_for_session("a1", "session-current-reuse").unwrap();
        assert_eq!(b.task_id, r.task_id, "本会话绑定到新任务");
        assert_eq!(b.session_id, "session-current-reuse");
        let old = store.tag_binding_for_session("a1", "old-session").unwrap();
        assert_eq!(old.task_id, "task-stale-other", "旧会话绑定不应被改写");
        let brief = std::fs::read_to_string(brief_path(&r.task_id)).unwrap();
        assert!(brief.contains("新简报正文"), "brief 应写新内容: {brief}");
        assert!(!brief.contains("旧简报正文"), "brief 不该残留旧内容: {brief}");
        assert_eq!(board.pair(&r.task_id).0, STAGE_DOING, "新建子任务应为进行中");

        drop(listener);
        restore_dsh_session(prev_sid);
        lead_test_restore(env);
    }

    // tba_dispatch 透传的 sid 必须压过 listener 自己的 env sid。
    #[test]
    fn task_new_for_session_binds_caller_not_listener() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("tasknew-explicit-session");
        let (listener, board) = test_lead_board_stub(&store);
        let env = lead_test_in_dir(&store, "s-explicit-listener");
        let prev_sid = set_dsh_session("session-listener");
        let (listener_lead, _) = bind_lead_task_id(&store, "p-test").unwrap();

        let r = task_new_for_session(
            &store, "p-test", "显式会话派活", "简报正文", "a3", Some("session-caller"),
        ).unwrap();
        let caller_lead = lead_task_id_for_session(&store, "p-test", "session-caller")
            .expect("应为发起会话建 lead 绑定");
        assert_ne!(caller_lead, listener_lead, "不能复用 listener 会话的 lead");
        assert_eq!(board.parent(&r.task_id), caller_lead, "子任务应挂发起会话 lead");
        assert!(board.note(&r.task_id).contains("简报正文"), "Teambition 备注应同步简报");
        assert_eq!(store.tag_binding_for_session("a3", "session-caller").unwrap().session_id, "session-caller");

        drop(listener);
        restore_dsh_session(prev_sid);
        lead_test_restore(env);
    }

    // 每个 session 独立从 a1 计数：别的会话用过的 a1/a2/a4 不占用本会话号段。
    #[test]
    fn next_agent_tag_restarts_per_session() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("next-tag-per-session");
        let prev_sid = set_dsh_session("session-tag-owner");

        store.set_tag_binding("a1", "task-old-1", "session-other-1", "p-test").unwrap();
        store.set_tag_binding("a2", "task-old-2", "other-2", "p-test").unwrap();
        store.set_tag_binding("a3", "task-mine", "tag-owner", "p-test").unwrap();
        store.set_tag_binding("a4", "task-old-4", "other-4", "p-test").unwrap();
        assert_eq!(next_agent_tag(&store).unwrap(), "a1", "本会话没用过 a1，旧会话的 a1 不占用");

        store.set_tag_binding("a1", "task-mine-1", "session-tag-owner", "p-test").unwrap();
        assert_eq!(next_agent_tag(&store).unwrap(), "a2", "本会话已用 a1（带 session- 前缀也认），下一个 a2");

        restore_dsh_session(prev_sid);
    }

    // 两个会话各有一个 a1：tag-map 键含 owner，查询/续派只认本会话。
    #[test]
    fn same_aN_is_isolated_between_sessions() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("tag-isolation-two-sessions");
        let prev_sid = set_dsh_session("session-b");
        store.set_tag_binding("a1", "task-a", "session-a", "p-test").unwrap();
        store.set_tag_binding("a1", "task-b", "session-b", "p-test").unwrap();
        assert_eq!(
            task_id_for_agent_tag_for_session(&store, "a1", "session-a").as_deref(),
            Some("task-a"),
        );
        assert_eq!(
            task_id_for_agent_tag_for_session(&store, "a1", "session-b").as_deref(),
            Some("task-b"),
        );
        assert_eq!(task_id_for_agent_tag(&store, "a1").as_deref(), Some("task-b"));
        assert_eq!(next_agent_tag(&store).unwrap(), "a2");
        assert_eq!(
            store.tag_binding_for_session("a1", "session-a").unwrap().task_id,
            "task-a",
        );
        restore_dsh_session(prev_sid);
    }

    // 子任务终答回灌必须按 task 所属 owner 唤醒，且禁止 bridge 回退到别的 root。
    #[test]
    fn child_reply_wakes_task_owner_not_current_session() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("child-reply-owner-wake");
        store.set_tag_binding("a2", "task-owned", "session-owner", "p-test").unwrap();
        let binding = store.tag_binding_for_session("a2", "session-owner").unwrap();
        let prev_sid = set_dsh_session("session-current");
        let prev_url = std::env::var("DSH_WEB_URL").ok();
        let prev_token = std::env::var("TBA_BRIDGE_TOKEN").ok();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::env::set_var("DSH_WEB_URL", &url);
        std::env::set_var("TBA_BRIDGE_TOKEN", "test-token");
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut raw = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 { break raw.len(); }
                raw.extend_from_slice(&chunk[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            let head = String::from_utf8_lossy(&raw[..header_end]).to_ascii_lowercase();
            let need = head.lines().find_map(|line| {
                line.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())
            }).unwrap_or(0);
            while raw.len() < header_end + need {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 { break; }
                raw.extend_from_slice(&chunk[..n]);
            }
            let body = String::from_utf8_lossy(&raw[header_end..]).to_string();
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            body
        });
        notify_child_reply_to_lead(&store, "a2", &binding, "OK Done");
        let body = server.join().unwrap();
        assert!(body.contains("\"sessionId\":\"session-owner\""), "按 task owner 唤醒: {body}");
        assert!(body.contains("\"strictSession\":true"), "终答禁止跨会话回退: {body}");
        assert!(!body.contains("session-current"), "不得唤醒当前会话: {body}");
        restore_dsh_session(prev_sid);
        match prev_url { Some(v) => std::env::set_var("DSH_WEB_URL", v), None => std::env::remove_var("DSH_WEB_URL") }
        match prev_token { Some(v) => std::env::set_var("TBA_BRIDGE_TOKEN", v), None => std::env::remove_var("TBA_BRIDGE_TOKEN") }
    }

    // 自动分配的 aN 撞上旧会话绑定也必须新建任务，并把 task_id/session_id 绑到当前会话。
    #[test]
    fn task_new_fresh_creates_new_task_and_binds_current_session() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("tasknew-fresh-bind");
        let (listener, board) = test_lead_board_stub(&store);
        let env = lead_test_in_dir(&store, "s-tasknew-fresh");
        let prev_sid = set_dsh_session("session-new-fresh");
        let (lead_id, _) = bind_lead_task_id(&store, "p-test").unwrap();

        store.set_tag_binding("a1", "task-old-session", "old-session", "p-test").unwrap();

        let r = task_new_fresh(&store, "p-test", "全新子代理", "新简报正文", "a1").unwrap();
        assert_ne!(r.task_id, "task-old-session", "自动 aN 不该复用旧会话 task_id");
        assert_eq!(board.parent(&r.task_id), lead_id, "子任务应挂当前会话 lead");
        let b = store.tag_binding("a1").unwrap();
        assert_eq!(b.task_id, r.task_id, "tag 应改绑到新任务");
        assert_eq!(b.session_id, "session-new-fresh", "绑定 session 应是当前会话");
        assert_eq!(b.project_id, "p-test");
        let brief = std::fs::read_to_string(brief_path(&r.task_id)).unwrap();
        assert!(brief.contains("新简报正文"), "brief 应写新内容: {brief}");
        assert!(board.note(&r.task_id).contains("新简报正文"), "Teambition 备注应同步简报");
        assert_eq!(board.pair(&r.task_id).0, STAGE_DOING, "新建子任务应为进行中");

        assert_eq!(next_agent_tag(&store).unwrap(), "a2", "同会话第二个子代理从 a2 起");
        let r2 = task_new_fresh(&store, "p-test", "第二个子代理", "简报二", "a2").unwrap();
        assert_ne!(r2.task_id, r.task_id, "第二个子代理应是新任务");
        assert_eq!(board.parent(&r2.task_id), lead_id);
        assert_eq!(store.tag_binding("a2").unwrap().session_id, "session-new-fresh");

        drop(listener);
        restore_dsh_session(prev_sid);
        lead_test_restore(env);
    }

    #[test]
    fn next_agent_tag_ignores_child_session_after_ask() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("next-tag-child-session");
        let prev_sid = set_dsh_session("session-owner");
        store.set_tag_binding("a1", "task-a1", "session-owner", "p-test").unwrap();
        store.set_tag_binding("a2", "task-a2", "session-owner", "p-test").unwrap();

        // 子代理第一次 ask 回填 child session，绝不能让 aN 变回“未用”。
        store.fill_tag_child_session("task-a2", "child-a2");
        assert_eq!(next_agent_tag(&store).unwrap(), "a3");
        store.fill_tag_child_session("task-a1", "child-a1");
        assert_eq!(next_agent_tag(&store).unwrap(), "a3");

        restore_dsh_session(prev_sid);
    }

    #[test]
    fn fill_child_session_if_any_does_not_touch_owner() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("fill-child-wrapper");
        let prev_sid = set_dsh_session("child-ask-session");
        store.set_tag_binding("a2", "task-a2", "owner-session", "p-test").unwrap();
        fill_child_session_if_any(&store, "task-a2");
        let b = store.tag_binding_for_session("a2", "owner-session").unwrap();
        assert_eq!(b.session_id, "owner-session");
        assert_eq!(b.child_session_id, "child-ask-session");
        restore_dsh_session(prev_sid);
    }

    #[test]
    fn task_new_fresh_bumps_tag_when_active_tag_collides() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("tasknew-fresh-bump");
        let (listener, board) = test_lead_board_stub(&store);
        let env = lead_test_in_dir(&store, "s-tasknew-fresh-bump");
        let prev_sid = set_dsh_session("session-fresh-bump");
        let (lead_id, _) = bind_lead_task_id(&store, "p-test").unwrap();

        store.set_tag_binding("a2", "task-a2-active", "session-fresh-bump", "p-test").unwrap();
        store.update_task_state("task-a2-active", |s| {
            s.parent = lead_id.clone();
            s.session = "child-a2".into();
        }).unwrap();

        let r = task_new_fresh(&store, "p-test", "跳号新子代理", "正文", "a2").unwrap();
        assert_eq!(r.tag, "a3", "同 lead 下 a2 活动时必须跳到 a3");
        assert_eq!(r.task_id, store.tag_binding("a3").unwrap().task_id);
        assert_eq!(board.parent(&r.task_id), lead_id);
        assert_eq!(store.tag_binding("a2").unwrap().task_id, "task-a2-active");

        drop(listener);
        restore_dsh_session(prev_sid);
        lead_test_restore(env);
    }

    #[test]
    fn task_new_explicit_tag_preserves_child_session() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("tasknew-explicit-child");
        let (listener, _board) = test_lead_board_stub(&store);
        let env = lead_test_in_dir(&store, "s-tasknew-explicit-child");
        let prev_sid = set_dsh_session("session-explicit-reuse");
        let _ = bind_lead_task_id(&store, "p-test").unwrap();

        store.set_tag_binding("a2", "task-old", "session-explicit-reuse", "p-test").unwrap();
        store.fill_tag_child_session("task-old", "child-old");
        let r = task_new(&store, "p-test", "续派同一子代理", "新简报", "a2").unwrap();
        assert_eq!(r.task_id, "task-old");
        let b = store.tag_binding("a2").unwrap();
        assert_eq!(b.session_id, "session-explicit-reuse");
        assert_eq!(b.child_session_id, "child-old");

        drop(listener);
        restore_dsh_session(prev_sid);
        lead_test_restore(env);
    }

    #[test]
    fn next_agent_tag_errors_when_all_tags_exhausted() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("next-tag-exhausted");
        let prev_sid = set_dsh_session("session-full");
        for n in 1..=999 {
            store.set_tag_binding(&format!("a{n}"), &format!("task-{n}"), "session-full", "p-test").unwrap();
        }
        assert!(next_agent_tag(&store).is_err(), "a1..a999 用尽应报错");
        restore_dsh_session(prev_sid);
    }

    // sub 启动路径：历史 lead 带 fin: 标题 + 被批量收尾到终态，normalize 必须把它
    // 拉回「进行中」+「进行中」列，并把标题改成干净的 lead: <session_id>。
    #[test]
    fn sub_startup_normalizes_lead_from_closed_with_fin_title() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (store, _listener, board, lead_id, env) =
            closed_lead_board("lead-sub-normalize", "s-sub-normalize");
        let sid = std::env::var("DSH_SESSION_ID").unwrap_or_else(|_| "unknown".into());
        let want_title = format!("lead: {sid}");

        // 模拟历史遗留：远端与本地标题都带 fin:；任务已在「已完成」列。
        board.set_title(&lead_id, "lead:fin: 旧标题");
        store
            .patch_claim(
                &store
                    .load_claims()
                    .into_iter()
                    .find(|c| c.task_id == lead_id)
                    .unwrap()
                    .claim_id,
                |c| c.task_name = "lead:fin: 旧标题".into(),
            )
            .unwrap();
        assert_eq!(board.pair(&lead_id), (STAGE_CLOSED.into(), STAGE_CLOSED.into()));

        normalize_lead_for_sub_startup(&store, "p-test", &lead_id).unwrap();

        assert_eq!(board.pair(&lead_id), (STAGE_DOING.into(), STAGE_DOING.into()),
            "sub 启动应把 lead 拉回「进行中」+「进行中」列");
        assert_eq!(board.title(&lead_id), want_title, "远端标题不该残留 fin:");
        // claim 台账不再被 sub 启动路径读写：标题/阶段权威只在 Teambition。
        assert_eq!(board.pair(&lead_id).0, STAGE_DOING, "远端阶段要是进行中");
        lead_test_restore(env);
    }

    #[test]
    fn reap_external_done_closes_lead_in_closed_column_with_children_first() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("reap-closed-lead-children");
        let (_listener, board) = test_lead_board_stub(&store);
        let env = lead_test_in_dir(&store, "s-reap-closed");
        let now = chrono::Local::now().to_rfc3339();
        let lead = peer_claim("clm-reap-lead", "lead: 关列收尾", "waiting", "s-reap-closed", &now);
        board.set(&lead.task_id, STAGE_WAIT, STAGE_CLOSED); // 列已拖到已完成，状态还停在待回复
        store.append_claim(&lead).unwrap();
        let child = peer_claim("clm-reap-child", "a1: 子任务", "running", "s-reap-closed", &now);
        board.set(&child.task_id, STAGE_DOING, STAGE_DOING);
        store.append_claim(&child).unwrap();

        let msgs = reap_external_done(&store);
        assert!(msgs.iter().any(|m| m.contains("已同步 claim-less 任务")), "{msgs:?}");
        // sub 监听不再读写 claim：只按 Teambition 终态列同步 lead 自己，不动子任务台账。
        assert_eq!(store.get_claim(&child.claim_id).unwrap().stage_to, STAGE_DOING, "子任务 claim 不再被 sub 收尾");
        assert_eq!(board.pair(&lead.task_id), (STAGE_CLOSED.to_string(), STAGE_CLOSED.to_string()));
        lead_test_restore(env);
    }

    #[test]
    fn reap_external_done_upgrades_done_lead_in_closed_column_with_children() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("reap-closed-lead-done");
        let (_listener, board) = test_lead_board_stub(&store);
        let env = lead_test_in_dir(&store, "s-reap-closed-done");
        let now = chrono::Local::now().to_rfc3339();
        let lead = peer_claim("clm-reap-done-lead", "lead: 已解决关列", "done", "s-reap-closed-done", &now);
        board.set(&lead.task_id, STAGE_DONE, STAGE_CLOSED); // claim 已结束，状态卡在已解决
        board.set_title(&lead.task_id, "lead: 已解决关列");
        store.append_claim(&lead).unwrap();
        let child = peer_claim("clm-reap-done-child", "a1: 子任务", "running", "s-reap-closed-done", &now);
        board.set(&child.task_id, STAGE_DOING, STAGE_DOING);
        store.append_claim(&child).unwrap();

        let msgs = reap_external_done(&store);
        assert!(msgs.iter().any(|m| m.contains("已同步 claim-less 任务")), "{msgs:?}");
        assert_eq!(board.pair(&lead.task_id), (STAGE_CLOSED.to_string(), STAGE_CLOSED.to_string()), "列5+已解决也要升级为已完成");
        lead_test_restore(env);
    }
}
