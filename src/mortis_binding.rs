//! mortis-lead 绑定/print 会话：全部经 mortis-memory HTTP API（单写者）。
//! TBA 侧不再持有 mortis-lead MMKV 读写路径；离线、非 2xx、ok:false 都直接失败，
//! 不重试、不落队、不写本地兜底。print 订阅读失败按“空订阅 + stderr 告警”处理。

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

/// mortis-memory HTTP 默认地址；MORTIS_HOST / MORTIS_BASE_URL 可覆盖。
pub const MORTIS_HTTP_DEFAULT: &str = "http://127.0.0.1:51403";
#[cfg(test)]
pub(crate) static TEST_LOCK: Mutex<()> = Mutex::new(());

fn mortis_http_base() -> String {
    for key in ["MORTIS_HOST", "MORTIS_BASE_URL"] {
        if let Ok(v) = std::env::var(key) {
            let v = v.trim().trim_end_matches('/').to_string();
            if !v.is_empty() { return v; }
        }
    }
    MORTIS_HTTP_DEFAULT.to_string()
}

fn http_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(3))
        .build()
        .map_err(|e| format!("构建 HTTP 客户端失败: {e}"))
}

/// 写前探活：mortis-memory 必须在线；离线直接失败，不重试、不落队、不写本地。
fn ensure_mortis_online(client: &reqwest::blocking::Client, base: &str) -> Result<(), String> {
    let url = format!("{}/health", base.trim_end_matches('/'));
    let resp = client.get(&url).send()
        .map_err(|e| format!("mortis-memory 离线（{url}）: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("mortis-memory 离线（{url}）: HTTP {}", resp.status()));
    }
    Ok(())
}

/// 通用 GET JSON：非 2xx 或 ok:false 直接失败。
fn get_json(client: &reqwest::blocking::Client, base: &str, path: &str) -> Result<serde_json::Value, String> {
    let url = format!("{}{}", base.trim_end_matches('/'), path);
    let resp = client.get(&url).send()
        .map_err(|e| format!("mortis-memory 不可达（{url}）: {e}"))?;
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(format!("mortis-memory HTTP {status}: {}", text.trim()));
    }
    let v: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("mortis-memory 响应非法 JSON: {e}"))?;
    if v.get("ok").and_then(|x| x.as_bool()) == Some(false) {
        let err = v.get("error").and_then(|x| x.as_str()).unwrap_or("未知错误");
        return Err(format!("mortis-memory 返回失败: {err}"));
    }
    Ok(v)
}

/// 一次 POST 的 JSON：规范字段 leadN；n 为兼容别名。
fn bind_payload(n: u32, session: &str, cwd: &str, project: &str, task_id: &str) -> serde_json::Value {
    serde_json::json!({
        "leadN": n,
        "n": n,
        "session": session.trim(),
        "cwd": cwd.trim(),
        "project": project.trim(),
        "task_id": task_id.trim(),
    })
}

fn post_binding(base: &str, payload: &serde_json::Value) -> Result<(), String> {
    let url = format!("{}/api/lead/bind", base.trim_end_matches('/'));
    let client = http_client()?;
    ensure_mortis_online(&client, base)?;
    let resp = client.post(&url).json(payload).send()
        .map_err(|e| format!("mortis-memory 不可达（{url}）: {e}"))?;
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(format!("mortis-memory HTTP {status}: {}", text.trim()));
    }
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
        if v.get("ok").and_then(|x| x.as_bool()) == Some(false) {
            let err = v.get("error").and_then(|x| x.as_str()).unwrap_or("未知错误");
            return Err(format!("mortis-memory 绑定失败: {err}"));
        }
    }
    Ok(())
}

/// 经 mortis-memory HTTP API 写完整 leadN 绑定；TBA 不持有本地 mortis-lead 存储。
pub fn write_binding(n: u32, session: &str, cwd: &str, project: &str, task_id: &str) -> Result<(), String> {
    write_binding_to(&mortis_http_base(), n, session, cwd, project, task_id)
}

pub(crate) fn write_binding_to(
    base: &str, n: u32, session: &str, cwd: &str, project: &str, task_id: &str,
) -> Result<(), String> {
    let session = session.trim();
    if n == 0 { return Err("leadN 必须是正整数".into()); }
    if session.is_empty() { return Err("session 不能为空".into()); }
    if cwd.trim().is_empty() { return Err("cwd 不能为空".into()); }
    post_binding(base, &bind_payload(n, session, cwd, project, task_id))
}

fn norm_path(s: &str) -> String {
    s.trim()
        .trim_end_matches(|c| c == '\\' || c == '/')
        .to_lowercase()
}

fn project_binding_at(cwd: &str) -> Option<String> {
    let mut dir = Some(Path::new(cwd));
    while let Some(d) = dir {
        let path = d.join(".tba").join("project");
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Some(line) = text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty() && !line.starts_with('#'))
            {
                return Some(line.to_string());
            }
        }
        dir = d.parent();
    }
    None
}

fn field<'a>(v: &'a serde_json::Value, name: &str) -> &'a str {
    v.get(name).and_then(|x| x.as_str()).unwrap_or("").trim()
}

fn binding_n(v: &serde_json::Value) -> u32 {
    v.get("leadN").and_then(|x| x.as_u64())
        .or_else(|| v.get("n").and_then(|x| x.as_u64()))
        .unwrap_or(0) as u32
}

/// session set：按 cwd/project 从 /api/lead/bindings 命中 leadN，
/// 再以该条完整字段 POST /api/lead/bind，禁止只更新 session 造成半绑定。
pub fn set_named_session_for_cwd(cwd: &str, session: &str) -> Result<u32, String> {
    set_named_session_for_cwd_to(&mortis_http_base(), cwd, session)
}

pub(crate) fn set_named_session_for_cwd_to(
    base: &str, cwd: &str, session: &str,
) -> Result<u32, String> {
    let session = session.trim();
    if session.is_empty() { return Err("session 不能为空".into()); }
    let cwd = cwd.trim();
    if cwd.is_empty() { return Err("cwd 不能为空".into()); }
    let project = project_binding_at(cwd)
        .or_else(|| {
            Path::new(cwd.trim_end_matches(|c| c == '\\' || c == '/'))
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
        })
        .unwrap_or_default();
    let wanted_cwd = norm_path(cwd);
    let wanted_project = norm_path(&project);

    let client = http_client()?;
    ensure_mortis_online(&client, base)?;
    let v = get_json(&client, base, "/api/lead/bindings")?;
    let bindings = v.get("bindings").and_then(|x| x.as_array())
        .ok_or("mortis-memory /api/lead/bindings 缺 bindings")?;
    let hit = bindings.iter()
        .find(|b| {
            let bound_cwd = norm_path(field(b, "cwd"));
            let bound_project = norm_path(field(b, "project"));
            (!wanted_project.is_empty() && bound_project == wanted_project)
                || (!wanted_cwd.is_empty() && bound_cwd == wanted_cwd)
        })
        .ok_or_else(|| format!("工作区 {cwd} 未绑定 leadN"))?;
    let n = binding_n(hit);
    if n == 0 { return Err("命中绑定缺 leadN".into()); }
    let bound_cwd = if field(hit, "cwd").is_empty() { cwd } else { field(hit, "cwd") };
    let bound_project = if field(hit, "project").is_empty() { project.as_str() } else { field(hit, "project") };
    let bound_task = field(hit, "task_id");
    write_binding_to(base, n, session, bound_cwd, bound_project, bound_task)?;
    Ok(n)
}

/// 一条已 print 的会话：ask -q 要按它的 sessionId 投递问题。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintSession {
    pub n: u32,
    pub session: String,
}

/// 解析 /api/lead/print-sessions 的单条 {leadN,sessionId}。
pub(crate) fn print_session_from(v: &serde_json::Value) -> Option<PrintSession> {
    let n = v.get("leadN").and_then(|x| x.as_u64())
        .or_else(|| v.get("n").and_then(|x| x.as_u64()))
        .unwrap_or(0) as u32;
    if n == 0 { return None }
    let sid = field(v, "sessionId");
    if sid.is_empty() || sid == "-" { return None }
    Some(PrintSession { n, session: sid.to_string() })
}

/// 当前所有已 print 的 mortis 会话（服务端已做空/'-'回退与 sid 去重），供 ask -q 逐条投递。
/// 读失败只告警并当没有订阅：ask 本身不能因为 mortis-memory 离线而失败。
pub fn print_sessions() -> Vec<PrintSession> {
    let Ok(client) = http_client() else {
        eprintln!("⚠ print 会话读取失败：HTTP 客户端不可用");
        return Vec::new()
    };
    let v = match get_json(&client, &mortis_http_base(), "/api/lead/print-sessions") {
        Ok(v) => v,
        Err(e) => {
            eprintln!("⚠ print 会话读取失败：{e}");
            return Vec::new()
        }
    };
    let Some(items) = v.get("sessions").and_then(|x| x.as_array()) else {
        eprintln!("⚠ print 会话读取失败：响应缺 sessions");
        return Vec::new()
    };
    let mut out: Vec<PrintSession> = Vec::new();
    for item in items {
        if let Some(p) = print_session_from(item) {
            if !out.iter().any(|x| x.session == p.session) { out.push(p) }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;

    /// 极简 HTTP server：按请求路径返回预设状态/body，记录全部原始请求报文。
    fn mock_server(
        routes: Vec<(&'static str, u16, &'static str)>,
        expected_requests: usize,
        captured: Arc<Mutex<Vec<String>>>,
    ) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        let handle = std::thread::spawn(move || {
            for stream in listener.incoming().take(expected_requests) {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                captured.lock().unwrap().push(req.clone());
                let first = req.lines().next().unwrap_or("");
                let (status, body) = routes.iter()
                    .find(|(path, _, _)| first.contains(path))
                    .map(|(_, s, b)| (*s, *b))
                    .unwrap_or((404, r#"{"ok":false,"error":"no route"}"#));
                let reason = if status == 200 { "OK" } else { "ERROR" };
                let resp = format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (base, handle)
    }

    fn joined(captured: &Arc<Mutex<Vec<String>>>) -> String {
        captured.lock().unwrap().join("\n---\n")
    }

    #[test]
    fn write_binding_offline_fails_without_local_state() {
        let err = write_binding_to("http://127.0.0.1:1", 2, "s-2", "d:/dev/mcp", "mcp", "t-9");
        assert!(err.is_err(), "离线写必须失败: {err:?}");
        assert!(err.unwrap_err().contains("离线"), "应给出离线原因");
    }

    #[test]
    fn write_binding_http_success_sends_full_fields() {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let (base, handle) = mock_server(vec![
            ("/health", 200, "{}"),
            ("/api/lead/bind", 200, r#"{"ok":true,"leadN":2,"n":2,"sessionId":"s-2"}"#),
        ], 2, captured.clone());
        write_binding_to(&base, 2, "s-2", "d:/dev/mcp", "mcp", "t-9").unwrap();
        let _ = handle.join();
        let req = joined(&captured);
        assert!(req.contains("GET /health"), "写前必须探活: {req}");
        assert!(req.contains("POST /api/lead/bind"), "缺 POST: {req}");
        assert!(req.contains("\"leadN\":2"), "缺 leadN: {req}");
        assert!(req.contains("\"n\":2"), "缺 n 别名: {req}");
        assert!(req.contains("\"session\":\"s-2\""), "缺 session: {req}");
        assert!(req.contains("\"cwd\":\"d:/dev/mcp\""), "缺 cwd: {req}");
        assert!(req.contains("\"project\":\"mcp\""), "缺 project: {req}");
        assert!(req.contains("\"task_id\":\"t-9\""), "缺 task_id: {req}");
    }

    #[test]
    fn write_binding_non_2xx_and_ok_false_fail() {
        for (status, body) in [(400u16, r#"{"ok":false,"error":"bad"}"#), (500u16, "boom")] {
            let captured = Arc::new(Mutex::new(Vec::new()));
            let (base, handle) = mock_server(vec![
                ("/health", 200, "{}"),
                ("/api/lead/bind", status, body),
            ], 2, captured.clone());
            let err = write_binding_to(&base, 3, "s-3", "d:/dev/mcp", "mcp", "t-x");
            let _ = handle.join();
            assert!(err.is_err(), "status={status} 必须失败");
        }
    }

    #[test]
    fn session_set_uses_bindings_api_and_full_post() {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let bindings = r#"{"ok":true,"bindings":[{"n":5,"leadN":5,"session":"old-sid","cwd":"d:/dev/mcp","project":"mcp","task_id":"t-5"}],"nextLeadN":6}"#;
        let (base, handle) = mock_server(vec![
            ("/health", 200, "{}"),
            ("/api/lead/bindings", 200, bindings),
            ("/api/lead/bind", 200, r#"{"ok":true,"leadN":5,"n":5,"sessionId":"new-sid"}"#),
        ], 4, captured.clone());
        let n = set_named_session_for_cwd_to(&base, "d:/dev/mcp", "new-sid").unwrap();
        let _ = handle.join();
        assert_eq!(n, 5);
        let req = joined(&captured);
        assert!(req.contains("GET /api/lead/bindings"), "缺 bindings 读取: {req}");
        assert!(req.contains("\"leadN\":5"), "缺 leadN: {req}");
        assert!(req.contains("\"session\":\"new-sid\""), "缺新 session: {req}");
        assert!(req.contains("\"cwd\":\"d:/dev/mcp\""), "cwd 半绑定: {req}");
        assert!(req.contains("\"project\":\"mcp\""), "project 半绑定: {req}");
        assert!(req.contains("\"task_id\":\"t-5\""), "task_id 半绑定: {req}");
    }

    #[test]
    fn session_set_offline_fails() {
        let err = set_named_session_for_cwd_to("http://127.0.0.1:1", "d:/dev/mcp", "s-9");
        assert!(err.is_err(), "离线 session set 必须失败: {err:?}");
    }

    #[test]
    fn print_sessions_maps_api_sessions() {
        let captured = Arc::new(Mutex::new(Vec::new()));
        let (base, handle) = mock_server(vec![
            ("/api/lead/print-sessions", 200,
                r#"{"ok":true,"sessions":[{"leadN":1,"sessionId":"s-a"},{"leadN":2,"sessionId":"s-b"},{"leadN":3,"sessionId":"s-a"},{"leadN":4,"sessionId":"-"}]}"#),
        ], 1, captured.clone());
        let old = std::env::var("MORTIS_HOST").ok();
        std::env::set_var("MORTIS_HOST", &base);
        let got = print_sessions();
        if let Some(v) = old { std::env::set_var("MORTIS_HOST", v); } else { std::env::remove_var("MORTIS_HOST"); }
        let _ = handle.join();
        assert_eq!(got, vec![
            PrintSession { n: 1, session: "s-a".into() },
            PrintSession { n: 2, session: "s-b".into() },
        ], "应按 sid 去重并跳过无效 sid");
        assert!(joined(&captured).contains("GET /api/lead/print-sessions"));
    }

    #[test]
    fn print_sessions_offline_returns_empty() {
        let old = std::env::var("MORTIS_HOST").ok();
        std::env::set_var("MORTIS_HOST", "http://127.0.0.1:1");
        let got = print_sessions();
        if let Some(v) = old { std::env::set_var("MORTIS_HOST", v); } else { std::env::remove_var("MORTIS_HOST"); }
        assert!(got.is_empty(), "读失败应为空订阅");
    }
}
