//! tba sub --lead N（含 mortis）的会话绑定：写独立 mortis-lead MMKV。
//! 参照 mortis-memory/src/whitelist.rs 的 root/data_root/mmkv 与明文配置，但 store id 独立，
//! 不触碰 mortis-whitelist 的 conv:*/active_until:* 数据。

use mmkv_rs::{InitOptions, Mode, StoreConfig};
use std::io;
use std::path::{Path, PathBuf};

/// mortis-memory settings.json 的 data_root（其 mmkv_path() 会在下面追加 mmkv）。
pub const MORTIS_DATA_ROOT: &str = r"C:\Users\user\tba\mortis-memory";
pub const MMKV_SUBDIR: &str = "mmkv";
pub const STORE_ID: &str = "mortis-lead";
pub const KEY_LEAD_N: &str = "leadN";
pub const KEY_SESSION: &str = "session";
pub const KEY_CWD: &str = "cwd";
pub const KEY_PROJECT: &str = "project";
pub const KEY_TASK_ID: &str = "task_id";
/// mortis-memory 的 ##N print 订阅键前缀（与 mortis-memory/src/lead_mmkv.rs 一致）。
pub const PRINT_PREFIX: &str = "print:leadn:";

fn is_lock_error(error: &io::Error) -> bool {
    matches!(error.raw_os_error(), Some(32) | Some(33))
        || matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

/// 等共享 MMKV 文件解锁后再读，避免 mmkv-core 把被锁的 .crc 误判为 corrupt 并改名。
fn wait_until_readable(path: &Path) -> Result<(), String> {
    const RETRIES: usize = 50;
    const DELAY_MS: u64 = 100;
    if !path.exists() {
        return Ok(());
    }
    for attempt in 0..RETRIES {
        match std::fs::read(path) {
            Ok(_) => return Ok(()),
            Err(error)
                if is_lock_error(&error) && attempt + 1 < RETRIES =>
            {
                std::thread::sleep(std::time::Duration::from_millis(DELAY_MS));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(format!("等待 MMKV 文件解锁失败 {}: {error}", path.display()))
            }
        }
    }
    Ok(())
}

fn ensure_store_healthy(root: &Path) -> Result<(), String> {
    let data_path = root.join(STORE_ID);
    let crc_path = root.join(format!("{STORE_ID}.crc"));
    wait_until_readable(&data_path)?;
    wait_until_readable(&crc_path)?;
    let Ok(data) = std::fs::read(&data_path) else { return Ok(()) };
    let Ok(crc_bytes) = std::fs::read(&crc_path) else { return Ok(()) };
    let Some(meta) = mmkv_rs::meta::MetaInfo::read(&crc_bytes) else { return Ok(()) };
    let actual = meta.actual_size as usize;
    if actual == 0 {
        return if data.len() <= 4 || data[4..].iter().all(|&b| b == 0) {
            Ok(())
        } else {
            Err(format!("{STORE_ID} MMKV crc actual_size=0 but data exists"))
        }
    }
    if data.len() < 4 + actual {
        return Err(format!("{STORE_ID} MMKV data truncated"))
    }
    let crc = mmkv_rs::crc32::crc32(0, &data[4..4 + actual]);
    if crc != meta.crc_digest {
        return Err(format!(
            "{STORE_ID} MMKV crc mismatch: got {crc:08x}, expected {:08x}",
            meta.crc_digest
        ))
    }
    Ok(())
}

pub fn root_dir() -> PathBuf {
    PathBuf::from(MORTIS_DATA_ROOT).join(MMKV_SUBDIR)
}

/// 写 leadN/session/cwd/project/task_id 到 mortis-lead store，并立即 sync 落盘。
pub fn write_binding(n: u32, session: &str, cwd: &str, project: &str, task_id: &str) -> Result<(), String> {
    let session = session.trim();
    if n == 0 {
        return Err("leadN 必须是正整数".into());
    }
    if session.is_empty() {
        return Err("session 不能为空".into());
    }
    let root = root_dir();
    std::fs::create_dir_all(&root)
        .map_err(|e| format!("创建 MMKV 目录 {} 失败：{e}", root.display()))?;
    ensure_store_healthy(&root)?;
    mmkv_rs::init(InitOptions {
        root_dir: Some(&root),
        ..Default::default()
    })
    .map_err(|e| e.to_string())?;
    let store = mmkv_rs::open(
        STORE_ID,
        &StoreConfig::new().mode(Mode::MULTI_PROCESS),
    )
    .map_err(|e| e.to_string())?;
    let n_text = n.to_string();
    for (key, value) in [
        (KEY_LEAD_N, n_text.as_str()),
        (KEY_SESSION, session),
        (KEY_CWD, cwd.trim()),
        (KEY_PROJECT, project.trim()),
        (KEY_TASK_ID, task_id.trim()),
    ] {
        store.put_str(key, value).map_err(|e| e.to_string())?;
    }
    // 按 leadN 另存一份；全局键只表示最近启动的 lead，切换后不能覆盖旧 lead 的绑定。
    for (field, value) in [
        ("session", session),
        ("cwd", cwd.trim()),
        ("project", project.trim()),
        ("task_id", task_id.trim()),
    ] {
        store
            .put_str(&format!("lead:{n}.{field}"), value)
            .map_err(|e| e.to_string())?;
    }
    store.sync();
    Ok(())
}

/// 打开共享的 mortis-lead store（与 mortis-memory 多进程共用同一处）。
fn open_store() -> Result<mmkv_rs::Mmkv, String> {
    let root = root_dir();
    std::fs::create_dir_all(&root)
        .map_err(|e| format!("创建 MMKV 目录 {} 失败：{e}", root.display()))?;
    ensure_store_healthy(&root)?;
    mmkv_rs::init(InitOptions {
        root_dir: Some(&root),
        ..Default::default()
    })
    .map_err(|e| e.to_string())?;
    mmkv_rs::open(
        STORE_ID,
        &StoreConfig::new().mode(Mode::MULTI_PROCESS),
    )
    .map_err(|e| e.to_string())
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

fn value_of<'a>(all: &'a [(String, String)], key: &str) -> &'a str {
    all.iter()
        .find(|(k, _)| k.as_str() == key)
        .map(|(_, v)| v.trim())
        .unwrap_or("")
}

/// 按 bridge leadBindingsForCwd 规则找工作区对应的 leadN，并只更新 lead:N.session。
pub fn set_named_session_for_cwd(cwd: &str, session: &str) -> Result<u32, String> {
    let session = session.trim();
    if session.is_empty() {
        return Err("session 不能为空".into());
    }
    let cwd = cwd.trim();
    if cwd.is_empty() {
        return Err("cwd 不能为空".into());
    }
    let project = project_binding_at(cwd)
        .or_else(|| {
            Path::new(cwd.trim_end_matches(|c| c == '\\' || c == '/'))
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
        })
        .unwrap_or_default();
    let wanted_cwd = norm_path(cwd);
    let wanted_project = norm_path(&project);

    let store = open_store()?;
    store.check_content_changed();
    let all: Vec<(String, String)> = store
        .all_keys()
        .into_iter()
        .map(|key| {
            let value = store.get_str(&key).unwrap_or_default();
            (key, value)
        })
        .collect();
    let mut ns: Vec<u32> = Vec::new();
    for (key, _) in &all {
        if let Some(rest) = key.strip_prefix("lead:").and_then(|s| s.strip_suffix(".session")) {
            if let Ok(n) = rest.parse::<u32>() {
                if n > 0 && !ns.contains(&n) {
                    ns.push(n);
                }
            }
        }
    }
    if let Ok(n) = value_of(&all, "leadN").parse::<u32>() {
        if n > 0 && !value_of(&all, "session").is_empty() && !ns.contains(&n) {
            ns.push(n);
        }
    }
    ns.sort_unstable();

    let hit = ns
        .into_iter()
        .find(|n| {
            let named = format!("lead:{n}.session");
            let (bound_cwd, bound_project) = if value_of(&all, &named).is_empty() {
                (value_of(&all, "cwd"), value_of(&all, "project"))
            } else {
                (
                    value_of(&all, &format!("lead:{n}.cwd")),
                    value_of(&all, &format!("lead:{n}.project")),
                )
            };
            (!wanted_project.is_empty() && norm_path(bound_project) == wanted_project)
                || (!wanted_cwd.is_empty() && norm_path(bound_cwd) == wanted_cwd)
        })
        .ok_or_else(|| format!("工作区 {cwd} 未绑定 leadN"))?;

    let key = format!("lead:{hit}.session");
    store.put_str(&key, session).map_err(|e| e.to_string())?;
    store.sync();
    Ok(hit)
}

/// 一条已 print 的会话：ask -q 要按它的 sessionId 投递问题。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintSession {
    pub n: u32,
    pub session: String,
}

/// 从一条 print 订阅解析可投递的会话。
/// 精确键/字段：键 print:leadn:<n>:<scope>:<id>，值 JSON 带 leadN/sessionId
/// （mortis-memory/src/lead_mmkv.rs print_key + dsh_lead.lua write_print_sub）。
/// sessionId 空或 "-" 视为无有效订阅 sid，回退到 lead:<n>.session（与 lead_push 一致）。
pub(crate) fn print_session_from(n_from_key: u32, value: &str, all: &[(String, String)]) -> Option<PrintSession> {
    let v: serde_json::Value = serde_json::from_str(value).ok()?;
    let n = v.get("leadN").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
    let n = if n > 0 { n } else { n_from_key };
    if n == 0 { return None }
    let sid = v.get("sessionId").and_then(|x| x.as_str()).unwrap_or("").trim();
    let sid = if sid.is_empty() || sid == "-" {
        let named = format!("lead:{n}.session");
        all.iter().find(|(k, _)| k == &named).map(|(_, v)| v.trim()).unwrap_or("")
    } else {
        sid
    };
    if sid.is_empty() || sid == "-" { return None }
    Some(PrintSession { n, session: sid.to_string() })
}

/// 当前所有已 print 的 mortis 会话（按 session 去重），供 ask -q 逐条投递。
/// 读失败只当没有订阅：ask 本身不能因为 MMKV 读不到而失败。
pub fn print_sessions() -> Vec<PrintSession> {
    let Ok(store) = open_store() else { return Vec::new() };
    store.check_content_changed();
    let all: Vec<(String, String)> = store.all_keys().into_iter()
        .map(|key| {
            let value = store.get_str(&key).unwrap_or_default();
            (key, value)
        })
        .collect();
    let mut out: Vec<PrintSession> = Vec::new();
    for (key, value) in &all {
        if !key.starts_with(PRINT_PREFIX) { continue }
        let key_n = key[PRINT_PREFIX.len()..].split(':').next()
            .and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0);
        let Some(p) = print_session_from(key_n, value, &all) else { continue };
        if !out.iter().any(|x| x.session == p.session) { out.push(p) }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_store_match_lead_store() {
        assert_eq!(STORE_ID, "mortis-lead");
        assert_eq!(KEY_LEAD_N, "leadN");
        assert_eq!(KEY_SESSION, "session");
        assert_eq!(KEY_CWD, "cwd");
        assert_eq!(KEY_PROJECT, "project");
        assert_eq!(KEY_TASK_ID, "task_id");
        assert_eq!(root_dir().file_name().and_then(|s| s.to_str()), Some("mmkv"));
        assert_eq!(PRINT_PREFIX, "print:leadn:");
    }

    #[test]
    fn print_session_uses_subscription_session_id() {
        let all = vec![(PRINT_PREFIX.to_string() + "1:group:g1", r#"{"leadN":1,"sessionId":"session-a"}"#.to_string())];
        let got = print_session_from(1, &all[0].1, &all).unwrap();
        assert_eq!(got, PrintSession { n: 1, session: "session-a".into() });
    }

    #[test]
    fn print_session_falls_back_to_named_binding_when_sid_missing_or_dash() {
        let all = vec![
            (PRINT_PREFIX.to_string() + "2:group:g2", r#"{"leadN":2,"sessionId":"-"}"#.to_string()),
            ("lead:2.session".to_string(), "session-bound".to_string()),
        ];
        let got = print_session_from(2, &all[0].1, &all).unwrap();
        assert_eq!(got, PrintSession { n: 2, session: "session-bound".into() });
        let empty = r#"{"leadN":2,"sessionId":""}"#;
        assert_eq!(print_session_from(2, empty, &all).unwrap().session, "session-bound");
    }

    #[test]
    fn print_session_skips_when_no_valid_sid() {
        let all = vec![(PRINT_PREFIX.to_string() + "3:group:g3", r#"{"leadN":3,"sessionId":"-"}"#.to_string())];
        assert!(print_session_from(3, &all[0].1, &all).is_none());
    }
}
