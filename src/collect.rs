//! tba lead collect：子代理结论先暂存，收齐后只写一条 lead report。
//! OK 只取一句结论；报告正文含 FAIL 才展开全文诊断。

use crate::config::{STAGE_CLOSED, STAGE_DONE};
use crate::ops::{
    current_agent, find_active_lead, is_agent_tag, lead_report, read_task_notes,
    tag_prefix_of_title, task_id_for_agent_tag, Ctx,
};
use crate::store::{Claim, Store};

#[derive(Debug, Clone, PartialEq)]
struct CollectItem {
    tag: String,
    task_id: String,
    failed: bool,
    line: String,
    full: String,
}

fn collect_item(tag: &str, task_id: &str, note: &str) -> CollectItem {
    let full = note.trim().to_string();
    let first = full
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let token: String = first
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != ':' && *c != '：')
        .collect();
    // 报告口径：空报告或首行 FAIL 才按失败展开全文。
    let failed = full.is_empty() || token.eq_ignore_ascii_case("FAIL");
    let rest = if token.eq_ignore_ascii_case("FAIL") || token.eq_ignore_ascii_case("OK") {
        &first[token.len()..]
    } else {
        first
    };
    let conclusion = rest
        .trim_start_matches(|c: char| matches!(c, ':' | '：' | '-' | '—' | ' ' | '\t'))
        .trim();
    let line = if conclusion.is_empty() {
        "（无结论）".to_string()
    } else {
        crate::events::summary(conclusion, 120)
    };
    CollectItem {
        tag: tag.to_string(),
        task_id: task_id.to_string(),
        failed,
        line,
        full,
    }
}

fn format_collect_report(items: &[CollectItem]) -> String {
    let mut out = String::from("**lead collect 汇总（本会话子任务结论，只上报这一条）**");
    for it in items {
        if it.failed {
            out.push_str(&format!(
                "\n\n- {}（{}）FAIL，诊断全文：\n{}",
                it.tag, it.task_id, it.full
            ));
        } else {
            out.push_str(&format!("\n\n- {}（{}）：{}", it.tag, it.task_id, it.line));
        }
    }
    out
}

// 本会话 lead 的 task id：活动或已解决都算，parent 指向它就算本会话子任务。
fn collect_lead_ids(store: &Store) -> std::collections::HashSet<String> {
    let agent = current_agent();
    let mut ids = std::collections::HashSet::new();
    for c in store.load_claims() {
        if c.task_name.starts_with("lead:") && c.agent == agent {
            ids.insert(c.task_id);
        }
    }
    if let Some(c) = find_active_lead(store, &agent) {
        ids.insert(c.task_id);
    }
    ids
}

fn lead_child_claims(store: &Store) -> Vec<Claim> {
    let lead_ids = collect_lead_ids(store);
    let states = store.load_task_states();
    let agent = current_agent();
    store
        .load_claims()
        .into_iter()
        .filter(|c| {
            if c.task_name.starts_with("lead:") {
                return false;
            }
            let st = states.get(&c.task_id);
            if !is_agent_tag(st.map(|s| s.tag.as_str()).unwrap_or("")) {
                return false;
            }
            match st.and_then(|s| {
                if s.parent.trim().is_empty() {
                    None
                } else {
                    Some(s.parent.as_str())
                }
            }) {
                Some(p) => lead_ids.contains(p),
                None => c.agent == agent,
            }
        })
        .collect()
}

fn resolve_collect_task_id(store: &Store, target: &str) -> Result<String, String> {
    let t = target.trim();
    if t.is_empty() {
        return Err("collect 要给 aN 或 task_id".into());
    }
    if let Some(id) = task_id_for_agent_tag(store, t) {
        return Ok(id);
    }
    if store.load_claims().iter().any(|c| c.task_id == t) {
        return Ok(t.to_string());
    }
    Err(format!("找不到子任务「{t}」：给 aN（如 a1）或 task_id"))
}

// note 已读到时直接暂存；公共入口才去读 Teambition 备注。
fn lead_collect_one_with_note(
    store: &Store,
    target: &str,
    note: &str,
    auto: bool,
) -> Result<String, String> {
    let task_id = resolve_collect_task_id(store, target)?;
    let claim = store
        .load_claims()
        .into_iter()
        .find(|c| c.task_id == task_id)
        .ok_or_else(|| format!("找不到子任务「{target}」的 claim"))?;
    if claim.task_name.starts_with("lead:") {
        return Err("collect 只收子任务结论，不给 lead 任务".into());
    }
    if claim.stage_to != STAGE_DONE {
        return Err(format!(
            "子任务 {} 还没 OK（当前「{}」）：等它 ask --done --text 写完报告再 collect",
            target, claim.stage_to
        ));
    }
    let tag = if is_agent_tag(target.trim()) {
        target.trim().to_string()
    } else {
        let st = store.task_state(&task_id).unwrap_or_default();
        if is_agent_tag(st.tag.trim()) {
            st.tag.trim().to_string()
        } else {
            tag_prefix_of_title(&claim.task_name)
                .unwrap_or("a?")
                .to_string()
        }
    };
    store.update_task_state(&task_id, |s| {
        s.collect_staged = true;
        s.collect_reported = false;
        s.collect_tag = tag.clone();
        s.collect_note = note.to_string();
    })?;
    let mut msg = format!("已暂存 {tag}（{task_id}）的结论；不回 OK、不写 lead report。");
    if auto && lead_children_all_ok(store) {
        if lead_collect_all(store)?.is_some() {
            msg.push_str(" 本会话子任务已齐，自动汇总上报一条。");
        }
    }
    Ok(msg)
}

fn lead_children_all_ok(store: &Store) -> bool {
    let kids = lead_child_claims(store);
    !kids.is_empty()
        && kids.iter().all(|c| {
            if c.stage_to == STAGE_DONE || c.stage_to == STAGE_CLOSED {
                true
            } else {
                store
                    .task_state(&c.task_id)
                    .map(|s| s.collect_reported)
                    .unwrap_or(false)
            }
        })
}

/// tba lead collect aN：读回子任务报告并暂存；不写 lead report、不回 OK 给子代理。
pub fn lead_collect_one(store: &Store, target: &str, auto: bool) -> Result<String, String> {
    let task_id = resolve_collect_task_id(store, target)?;
    let mut ctx = Ctx::new(store.clone(), false)?;
    let notes = read_task_notes(&mut ctx, &[task_id])?;
    let note = notes.into_iter().next().map(|(_, n)| n).unwrap_or_default();
    lead_collect_one_with_note(store, target, &note, auto)
}

/// tba lead collect：本会话所有已 OK 未上报的子任务，聚合后只写一条 lead report。
pub fn lead_collect_all(store: &Store) -> Result<Option<String>, String> {
    let kids = lead_child_claims(store);
    let mut notes = std::collections::HashMap::new();
    let mut need_remote = Vec::new();
    for c in &kids {
        if c.stage_to != STAGE_DONE {
            continue;
        }
        let st = store.task_state(&c.task_id).unwrap_or_default();
        if st.collect_reported {
            continue;
        }
        if st.collect_staged && !st.collect_note.is_empty() {
            notes.insert(c.task_id.clone(), st.collect_note);
        } else {
            need_remote.push(c.task_id.clone());
        }
    }
    if !need_remote.is_empty() {
        let mut ctx = Ctx::new(store.clone(), false)?;
        for (id, note) in read_task_notes(&mut ctx, &need_remote)? {
            notes.insert(id, note);
        }
    }
    lead_collect_all_with_notes(store, &kids, &notes)
}

fn lead_collect_all_with_notes(
    store: &Store,
    kids: &[Claim],
    notes: &std::collections::HashMap<String, String>,
) -> Result<Option<String>, String> {
    let mut items = Vec::new();
    for c in kids {
        if c.stage_to != STAGE_DONE {
            continue;
        }
        let st = store.task_state(&c.task_id).unwrap_or_default();
        if st.collect_reported {
            continue;
        }
        let note = notes.get(&c.task_id).cloned().unwrap_or_default();
        let tag = if !st.collect_tag.trim().is_empty() {
            st.collect_tag.trim().to_string()
        } else if is_agent_tag(st.tag.trim()) {
            st.tag.trim().to_string()
        } else {
            tag_prefix_of_title(&c.task_name)
                .unwrap_or("a?")
                .to_string()
        };
        items.push(collect_item(&tag, &c.task_id, &note));
    }
    if items.is_empty() {
        return Ok(None);
    }
    items.sort_by(|a, b| a.tag.cmp(&b.tag));
    let report = format_collect_report(&items);
    // 出口仍是 lead report；聚合后用户只收到这一条。
    lead_report(store, &report)?;
    for it in &items {
        store.update_task_state(&it.task_id, |s| {
            s.collect_reported = true;
            s.collect_staged = false;
            s.collect_note.clear();
        })?;
    }
    Ok(Some(report))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::tests::{
        lead_test_in_dir, lead_test_restore, peer_claim, test_mcp_stub, LEAD_ENV_LOCK,
    };
    use crate::ops::{lead_start, lead_title};

    fn tmp_store(tag: &str) -> Store {
        let root = std::env::temp_dir().join(format!("tba-collect-test-{tag}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Store { root }
    }

    // 单条 collect 只暂存，不写 lead report、不回 OK。
    #[test]
    fn collect_one_stages_note_without_report() {
        let store = tmp_store("one");
        let mut c = peer_claim("clm-a1", "a1: demo", "done", "a1", "2026-01-01T00:00:00+08:00");
        c.task_id = "task-a1".into();
        store.save_claims(&[c]).unwrap();
        store.set_tag_binding("a1", "task-a1", "", "p-test").unwrap();

        let msg = lead_collect_one_with_note(&store, "a1", "改了 X，测试通过
诊断细节", false).unwrap();
        assert!(msg.contains("已暂存"), "{msg}");
        let st = store.task_state("task-a1").unwrap();
        assert!(st.collect_staged);
        assert!(!st.collect_reported);
        assert_eq!(st.collect_note, "改了 X，测试通过
诊断细节");
        assert_eq!(st.collect_tag, "a1");
        assert!(!store.root.join("events.jsonl").exists(), "collect 不该发 wake/回 OK");
    }

    // OK 只取一句；FAIL 展开全文。
    #[test]
    fn collect_item_ok_line_and_fail_full() {
        let ok = collect_item("a1", "task-a1", "改了 X，测试通过
第二行细节");
        assert!(!ok.failed);
        assert_eq!(ok.line, "改了 X，测试通过");
        let fail = collect_item("a2", "task-a2", "FAIL a2
诊断第一行
诊断第二行");
        assert!(fail.failed);
        let report = format_collect_report(&[ok, fail]);
        assert!(report.contains("- a1（task-a1）：改了 X，测试通过"), "{report}");
        assert!(!report.contains("第二行细节"), "OK 不该展开全文: {report}");
        assert!(report.contains("诊断第一行"), "FAIL 该展开全文: {report}");
        assert!(report.contains("诊断第二行"), "FAIL 该展开全文: {report}");
    }

    // 批量汇总：两个已 OK 子任务只写一条 lead report，写完全部标记已上报。
    #[test]
    fn collect_all_aggregates_one_lead_report_and_marks_reported() {
        let _lock = LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("all");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-collect-all");
        let lead = lead_start(&store, &lead_title()).unwrap().claim;

        let mut a1 = peer_claim("clm-a1", "a1: one", "done", "a1", "2026-01-01T00:00:00+08:00");
        a1.task_id = "task-a1".into();
        let mut a2 = peer_claim("clm-a2", "a2: two", "done", "a2", "2026-01-01T00:00:00+08:00");
        a2.task_id = "task-a2".into();
        store.save_claims(&[lead.clone(), a1, a2]).unwrap();
        store.set_tag_binding("a1", "task-a1", "", "p-test").unwrap();
        store.set_tag_binding("a2", "task-a2", "", "p-test").unwrap();
        store.update_task_state("task-a1", |s| {
            s.tag = "a1".into();
            s.parent = lead.task_id.clone();
            s.collect_staged = true;
            s.collect_tag = "a1".into();
            s.collect_note = "改了 A，测试通过
细节".into();
        }).unwrap();
        store.update_task_state("task-a2", |s| {
            s.tag = "a2".into();
            s.parent = lead.task_id.clone();
            s.collect_staged = true;
            s.collect_tag = "a2".into();
            s.collect_note = "FAIL a2
编译报错在 main.rs:42".into();
        }).unwrap();

        let report = lead_collect_all(&store).unwrap().unwrap();
        assert!(report.contains("a1（task-a1）：改了 A，测试通过"), "{report}");
        assert!(report.contains("编译报错在 main.rs:42"), "FAIL 全文必须在汇总里: {report}");
        assert_eq!(report.matches("lead collect 汇总").count(), 1, "只写一条汇总");
        let st1 = store.task_state("task-a1").unwrap();
        let st2 = store.task_state("task-a2").unwrap();
        assert!(st1.collect_reported && st2.collect_reported);
        assert!(!st1.collect_staged && !st2.collect_staged);
        assert!(st1.collect_note.is_empty() && st2.collect_note.is_empty());
        assert!(lead_collect_all(&store).unwrap().is_none());
        lead_test_restore(env);
    }
}
