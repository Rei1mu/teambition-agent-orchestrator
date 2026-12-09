//! agent-map 的 magpie routing group 账号切换检测。
//!
//! 只读：从 DSH 投影缓存取当前模型；magpie 时 GET 本机 magpie 网关的
//! /v1/magpie/usage/requests，取同一 req（group/free 等）最近一条的
//! providerAccount/host，存进 tba data/mmkv 的独立 store。账号变了就给
//! agent-map 的 advice 降级，绝不读写 API key 或把密钥写进状态。

use mmkv_rs::StoreConfig;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 本地开关：设成 0/off/false/no 即关闭检测；默认开。
pub const SWITCH_ENV: &str = "TBA_AGENT_MAP_MAGPIE_SWITCH";
pub const REQUESTS_URL: &str = "http://127.0.0.1:3425/v1/magpie/usage/requests";
pub const STORE_ID: &str = "agent-map-magpie";
pub const KEY_LAST_ACCOUNT: &str = "lastAccount";
const TIMEOUT_MS: u64 = 1500;

pub fn enabled_from(value: Option<&str>) -> bool {
    !matches!(
        value.unwrap_or("").trim().to_ascii_lowercase().as_str(),
        "0" | "off" | "false" | "no"
    )
}

pub fn enabled() -> bool {
    enabled_from(std::env::var(SWITCH_ENV).ok().as_deref())
}

/// 当前会话模型：优先 modelSelection.lastUsed，回退 contextTimeline。
fn projection_model(v: &Value) -> Option<(String, String)> {
    for base in [
        "/record/rows/modelSelection/val/lastUsed",
        "/record/rows/contextTimeline/val",
    ] {
        let provider = v.pointer(&format!("{base}/provider")).and_then(Value::as_str);
        let model = v.pointer(&format!("{base}/model")).and_then(Value::as_str);
        if let (Some(p), Some(m)) = (provider, model) {
            if !p.is_empty() && !m.is_empty() {
                return Some((p.to_string(), m.to_string()));
            }
        }
    }
    None
}

/// 从 usage/requests 的 rows 里取同一 req 的最近一条账号指纹。
/// 只拼 provider/account/host，不碰密钥字段。
fn account_from_body(v: &Value, model: &str, provider: &str) -> Option<String> {
    let rows = v.pointer("/rows")?.as_array()?;
    for row in rows {
        let req = row.get("req").and_then(Value::as_str).unwrap_or("");
        if !req.eq_ignore_ascii_case(model) {
            continue;
        }
        let account = row.get("providerAccount").and_then(Value::as_str).unwrap_or("");
        let host = row.get("host").and_then(Value::as_str).unwrap_or("");
        if account.is_empty() && host.is_empty() {
            continue;
        }
        return Some(format!(
            "{}|{}|{}",
            provider.to_ascii_lowercase(),
            account,
            host
        ));
    }
    None
}

fn fetch_requests() -> Option<Value> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(TIMEOUT_MS))
        .connect_timeout(Duration::from_millis(TIMEOUT_MS))
        .build()
        .ok()?;
    let resp = client.get(REQUESTS_URL).send().ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().ok()
}

/// 当前账号指纹；任何失败都返回 None（agent-map 降级到原逻辑）。
pub fn current_account(v: &Value) -> Option<String> {
    let (provider, model) = projection_model(v)?;
    if !provider.eq_ignore_ascii_case("magpie") {
        return None;
    }
    account_from_body(&fetch_requests()?, &model, &provider)
}

fn namespace(data_root: &Path) -> mmkv_rs::Namespace {
    let root: PathBuf = data_root.join("mmkv");
    let _ = std::fs::create_dir_all(&root);
    mmkv_rs::Namespace::new(mmkv_rs::default_platform(), root)
}

/// 和上次 mmkv 记录比对；首次记录不算换号。写失败也不阻断 agent-map。
pub fn switched(data_root: &Path, current: &str) -> bool {
    let store = match namespace(data_root).open(STORE_ID, &StoreConfig::new()) {
        Ok(s) => s,
        Err(_) => return false,
    };
    let last = store.get_str(KEY_LAST_ACCOUNT);
    let changed = last.as_deref().is_some_and(|s| s != current);
    if last.as_deref() != Some(current) {
        if store.put_str(KEY_LAST_ACCOUNT, current).is_ok() {
            store.sync();
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_env_off_values() {
        for off in ["0", "off", "FALSE", " no "] {
            assert!(!enabled_from(Some(off)));
        }
        assert!(enabled_from(None));
        assert!(enabled_from(Some("1")));
    }

    #[test]
    fn projection_model_prefers_last_used_and_falls_back() {
        let v = serde_json::json!({"record": {"rows": {
            "modelSelection": {"val": {"lastUsed": {"provider": "magpie", "model": "group/free"}}},
            "contextTimeline": {"val": {"provider": "other", "model": "x"}}
        }}});
        assert_eq!(projection_model(&v), Some(("magpie".into(), "group/free".into())));
        let v2 = serde_json::json!({"record": {"rows": {
            "contextTimeline": {"val": {"provider": "magpie", "model": "group/free1"}}
        }}});
        assert_eq!(projection_model(&v2), Some(("magpie".into(), "group/free1".into())));
    }

    #[test]
    fn current_account_skips_non_magpie_without_http() {
        let v = serde_json::json!({
            "record": {"rows": {"modelSelection": {"val": {"lastUsed": {"provider": "other", "model": "group/free"}}}}}
        });
        assert_eq!(current_account(&v), None);
    }

    #[test]
    fn account_from_body_picks_same_req_and_never_stores_keys() {
        let body: Value = serde_json::from_str(
            r#"{"rows":[{"req":"group/free1","providerAccount":"other","host":"h"},{"req":"group/free","providerAccount":"ksai0721","host":"www.workbuddy.ai as ksai0721","apiKey":"sk-secret","credential":"secret"}]}"#,
        )
        .unwrap();
        let got = account_from_body(&body, "group/free", "magpie").unwrap();
        assert_eq!(got, "magpie|ksai0721|www.workbuddy.ai as ksai0721");
        assert!(!got.contains("secret"));
    }

    #[test]
    fn switched_first_seen_is_not_a_switch() {
        let root = std::env::temp_dir().join(format!("tba-magpie-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        assert!(!switched(&root, "magpie|a|h"));
        assert!(!switched(&root, "magpie|a|h"));
        assert!(switched(&root, "magpie|b|h"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
