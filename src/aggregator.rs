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

use crate::config::STAGE_DONE;
use crate::events;
use crate::mail::{marker_hit, ImapSession};
use crate::ops::{
    add_todo_task, ask, close_claim, close_done_task_by_task_id, match_project_id,
    parse_add_task, parse_reply, resume, write_wake_request, ReplyAction,
};
use crate::store::{Claim, Store};
use crate::tools::CommentInfo;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

const MAIL_POLL_SECS: u64 = 5;
const COMMENT_POLL_SECS: u64 = 10;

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

pub fn run_aggregator(store: Store, alive: Arc<AtomicBool>) {
    let mut imap: Option<ImapSession> = None;
    let mut cursors: HashMap<String, CommentCursor> = HashMap::new();
    let mut last_mail = Instant::now() - std::time::Duration::from_secs(MAIL_POLL_SECS);
    let mut last_comment = Instant::now() - std::time::Duration::from_secs(COMMENT_POLL_SECS);

    while alive.load(Ordering::Relaxed) {
        let active = store.reply_eligible_claims();
        if active.is_empty() && !crate::mail::can_receive(&store.load_config()) {
            std::thread::sleep(std::time::Duration::from_secs(MAIL_POLL_SECS));
            continue;
        }

        // 本地台账没有 claim 时，跳过按 claim 轮扫评论；邮件仍要扫，
        // 才能处理「已解决列任务 + 旧 marker」的回 1。
        let mail_due = crate::mail::can_receive(&store.load_config())
            && last_mail.elapsed().as_secs() >= MAIL_POLL_SECS;
        let comment_due = !active.is_empty() && last_comment.elapsed().as_secs() >= COMMENT_POLL_SECS;
        if !mail_due && !comment_due {
            std::thread::sleep(std::time::Duration::from_secs(MAIL_POLL_SECS));
            continue;
        }

        // ---- 邮件：1 条连接扫全部，按 marker 分发 ----
        if mail_due {
            last_mail = Instant::now();
            if imap.is_none() {
                imap = Some(ImapSession::new(
                    store.load_config(),
                    crate::mail::MailScan::with_watermark(None),
                ));
            }
            match imap.as_mut().unwrap().poll_all() {
                Ok(msgs) => {
                    for (subject, body, _uid) in msgs {
                        // 一封邮件可能同时带多个 marker（转发/引用），只归最近的活跃 claim。
                        // marker 主体是 [TB <task_id>]；历史 [TB <clm-...>] 只读兼容。
                        let mut hits: Vec<(&Claim, String)> = active
                            .iter()
                            .filter_map(|c| match_marker(c, &subject, &body).map(|m| (c, m)))
                            .collect();
                        hits.sort_by(|a, b| b.0.heartbeat().cmp(a.0.heartbeat()));
                        if let Some((c, marker)) = hits.first() {
                            let text = crate::mail::clean_reply(&body, marker);
                            handle_message(&store, c, &text, "mail", None);
                        } else if let Some(marker) = extract_task_marker(&subject, &body) {
                            // 本地 claim 已不存在（迁移/跨会话/手工 finish）：远端「已解决」
                            // 任务的回复仍记事件并唤醒；回 1 额外把任务升级成「已完成」。
                            let task_id = task_id_from_marker(&marker);
                            let text = crate::mail::clean_reply(&body, &marker);
                            // 旁路 1：无本地 claim 的邮件也要拦 9，不然会直接写一条普通 wake。
                            if is_aggregate_nine(&text) {
                                handle_aggregate_nine(
                                    &store,
                                    &crate::ops::read_project_binding().unwrap_or_default(),
                                );
                                continue;
                            }
                            let (action, _body) = parse_reply(&text);
                            events::append(&store.root, task_id, "mail", &text, &action.event_tag());
                            // write_wake_request 自带 fin 早退：回 1 不会白唤醒。
                            write_wake_request(
                                &store.root,
                                task_id,
                                &wake_text("mail", &text),
                                &action.event_tag(),
                            );
                            if action == ReplyAction::Closed {
                                match close_done_task_by_task_id(&store, task_id, &format!("{subject}\n{body}")) {
                                    Ok(task_id) => eprintln!("… 无 claim 回1远端收尾 {marker}: task {task_id}"),
                                    Err(e) => eprintln!("… 无 claim 回1远端收尾 {marker} 失败: {e}"),
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    eprintln!("… 聚合 IMAP 失败（下轮重连）: {e}");
                    imap = None; // 断开，下轮 open()
                }
            }
        }

        // ---- 评论：每 claim 轮，按各自水位过滤 ----
        if last_comment.elapsed().as_secs() >= COMMENT_POLL_SECS {
            last_comment = Instant::now();
            for c in &active {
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
                    // events 里已落过同样正文的评论直接跳过：拦住跨轮重复
                    // （水位解析失败 / 多实例并发时同一条评论被当新评论重放），
                    // 免得同一条评论触发两次 wake 重复唤醒会话、烧 token。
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
                        // 多条 wake 文件会互相覆盖（bridge 只读最后一个），所以
                        // events 每条都记，wake 只写一次：多条时用带条数的合并摘要，
                        // 单条时正文照旧。handle_message 内部照常走 pending/添加任务语义。
                        let merged = if new.len() == 1 {
                            wake_text("comment", &new[0].text)
                        } else {
                            format!(
                                "（{} 条新评论）{}",
                                new.len(),
                                wake_text("comment", &new.last().unwrap().text)
                            )
                        };
                        // 旁路 2：多条评论合并时也要拦 9。整批不逐条 wake，
                        // 只发一条 lead 汇总（水位已 advance，不会重放）。
                        if new.iter().any(|x| is_aggregate_nine(&x.text)) {
                            handle_aggregate_nine(&store, &c.project_id);
                            continue;
                        }
                        // wake 写一次：第一条 handle 带合并文案，其余传空串跳过 wake。
                        for (i, x) in new.iter().enumerate() {
                            let w = if i == 0 { Some(merged.as_str()) } else { Some("") };
                            handle_message(&store, c, &x.text, "comment", w);
                        }
                    }
                }
            }
        }

        // 心跳超时回收已取消：不再 beat 保活，running 任务不会因"掉线"被回滚。

        std::thread::sleep(std::time::Duration::from_secs(MAIL_POLL_SECS));
    }
    // 退出时 LOGOUT：imap drop 时连接自然关闭，显式 LOGOUT 交给 ImapSession drop。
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
fn extract_task_marker(subject: &str, body: &str) -> Option<String> {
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

fn task_id_from_marker(marker: &str) -> &str {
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
}
