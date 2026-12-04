use crate::config::*;
use crate::mail;
use crate::ops::*;
use crate::store::Store;
use crate::Cmd;
use clap::Parser;
use std::io::Read;
use std::io::Write;

// 参数小修正：把 `-off` 改写成 `--off`。
//
// 用户和 agent 都会顺手写单横线（`tba go -off "..."`），clap 会把它当成 `-o -f -f`
// 直接报「unexpected argument」。这里做一次无损改写，比让人去背双横线靠谱。
fn normalize_args(args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    args.into_iter()
        .map(|a| {
            let s = a.to_string_lossy();
            if s == "-off" {
                return std::ffi::OsString::from("--off");
            }
            if let Some(rest) = s.strip_prefix("-off=") {
                return std::ffi::OsString::from(format!("--off={rest}"));
            }
            a
        })
        .collect()
}

// ask / lead report 的 stdout 只回执状态：成功 ok、失败 fail；
// 错误详情仍由 main 写 stderr 并返回非零退出码，状态流转和邮件逻辑不变。
fn status_only(result: Result<(), String>) -> Result<(), String> {
    match result {
        Ok(()) => {
            println!("ok");
            Ok(())
        }
        Err(e) => {
            println!("fail");
            Err(e)
        }
    }
}

// 自检：一条命令把「环境到底缺什么」全列出来。
//
// 为什么值得单独做：agent 排查「为什么跑不通」时会一个个试（which git / 看 token /
// 找 exe 路径 / 猜 data 在哪），每次都烧十几秒和一堆 token。这里一次全给。
fn doctor(store: &Store) -> String {
    let cfg = store.load_config();
    let mut s = String::new();

    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "?".to_string());
    s.push_str(&format!("exe:   {exe}\n"));
    s.push_str(&format!("版本:  {}\n", env!("CARGO_PKG_VERSION")));
    // PATH 里有没有 exe 所在目录：没有的话 agent 只能用绝对路径，`tba` 会报「找不到命令」。
    let exe_dir = std::path::Path::new(&exe)
        .parent()
        .map(|p| p.display().to_string().to_lowercase())
        .unwrap_or_default();
    let in_path = std::env::var("PATH")
        .unwrap_or_default()
        .split(';')
        .any(|p| p.trim_end_matches('\\').to_lowercase() == exe_dir.trim_end_matches('\\'));
    s.push_str(&format!(
        "PATH:  {}\n",
        if in_path {
            "已包含 exe 目录（新终端可直接 tba）"
        } else {
            "不含 exe 目录（要么用绝对路径，要么重装/重启终端）"
        }
    ));

    s.push_str(&format!(
        "令牌:  {}\n",
        match cfg.token() {
            Some(t) => format!("有（{}…，{} 位）", &t[..t.len().min(6)], t.len()),
            None => "没有（先 tba login --token <令牌>）".to_string(),
        }
    ));
    s.push_str(&format!("MCP:   {}\n", cfg.mcp_url));
    s.push_str(&format!("数据:  {}\n", store.root.display()));

    // git / GitButler：这两个是通用能力的地基，缺了 agent 会以为是自己的问题。
    match crate::gitbutler::git_available() {
        Some(v) => s.push_str(&format!("git:   {v}\n")),
        None => s.push_str("git:   没装（提交推送全不可用）\n"),
    }
    // 编译工具链（MSVC / Windows SDK）：编译 Windows 软件 / DLL 要用。
    // 来自 toolchain.toml 的指定位置，或环境变量，都没有就自动探测（vswhere 找 VS + Windows Kits）。
    // 这是「agent 该先去哪找」的权威答案：先查这里，别盲目扫盘。
    {
        let r = crate::toolchain::resolve(store);
        let (b, _l, _s) = crate::toolchain::verify(&r.tc);
        let mark = |ok: bool| if ok { "✓" } else { "✗" };
        let loc = |t: &str, ok: bool| -> String {
            if t.trim().is_empty() {
                "自动".to_string()
            } else {
                format!("{} {}", t.trim(), mark(ok))
            }
        };
        s.push_str(&format!(
            "msvc:  {}  (来源: {})
",
            loc(&r.tc.msvc_bin, b), r.source.label()
        ));
        s.push_str(&format!(
            "wsdk:  {}  (来源: {})
",
            if r.tc.winsdk_libs.trim().is_empty() { "自动".to_string() } else { r.tc.winsdk_libs.trim().to_string() },
            r.source.label()
        ));
        if r.needs_install() {
            s.push_str(&format!(
                "编译:  没找到 MSVC/Windows SDK。安装：VS {} ｜ Windows SDK {}
",
                crate::toolchain::MSVC_URL, crate::toolchain::WINSODK_URL
            ));
        } else if !r.ready() {
            s.push_str("编译:  位置已指定但不对（见上方 ✗），改设置页或重新检测
");
        } else {
            s.push_str("编译:  拿到位置后把 msvc_bin 加进 PATH、msvc_lib + winsdk_libs 加进 LIB，再 cargo build / cl.exe
");
        }
    }

    let gb = crate::gitbutler::detect(store);
    s.push_str(&format!(
        "but:   {}\n",
        match (&gb.version, gb.found) {
            (Some(v), _) => format!("{v}（{}）", gb.source.map(|x| x.label()).unwrap_or("?")),
            (None, true) => "装了但取不到版本".to_string(),
            (None, false) => "没装（tba gitbutler install 可装到运行目录）".to_string(),
        }
    ));
    if let Ok(root) = crate::git::repo_root() {
        s.push_str(&format!(
            "仓库:  {}（GitButler 项目: {}）\n",
            root.display(),
            if crate::git::is_gb_project(&root) { "是" } else { "否" }
        ));
    } else {
        s.push_str("仓库:  当前目录不在 git 仓库里\n");
    }
    // GitHub token：tba git create 唯一的外部依赖。只查环境变量，
    // 不跑 `git credential fill`（可能弹凭据窗）；git 凭据那条由命令自己兜底。
    let gh_env = ["GH_TOKEN", "GITHUB_TOKEN"]
        .iter()
        .find(|k| std::env::var(k).map(|v| !v.trim().is_empty()).unwrap_or(false));
    s.push_str(&format!(
        "GitHub: {}\n",
        match gh_env {
            Some(k) => format!("{k} 已设（tba git create 可建仓库）"),
            None => "没设 GH_TOKEN/GITHUB_TOKEN；若 `git push` 能用，tba git create 会读 git 凭据".to_string(),
        }
    ));

    // 字体：中文界面缺字体就会满屏口口，这条能直接定位。
    let fonts: Vec<&str> = [
        ("黑体", "C:/Windows/Fonts/simhei.ttf"),
        ("雅黑", "C:/Windows/Fonts/msyh.ttc"),
        ("等线", "C:/Windows/Fonts/Deng.ttf"),
        ("宋体", "C:/Windows/Fonts/simsun.ttc"),
    ]
    .iter()
    .filter(|(_, p)| std::path::Path::new(p).exists())
    .map(|(n, _)| *n)
    .collect();
    s.push_str(&format!(
        "字体:  {}\n",
        if fonts.is_empty() {
            "一个中文字体都没找到（界面会显示方块）".to_string()
        } else {
            fonts.join(" / ")
        }
    ));

    // 等待参数：这几个值配错会让「等回复」提前返回，是常见坑。
    s.push_str(&format!(
        "轮询:  ask 超时 {}s / 间隔 {}s / 邮件 {}s\n",
        cfg.wait_timeout_secs, cfg.wait_interval_secs, cfg.mail_poll_secs
    ));
    s.trim_end().to_string()
}


// 从正文首个非空行推断任务标题：`# xxx` 去掉 #，普通句子取前 60 字。
fn first_heading(body: &str) -> Option<String> {
    let first = body.lines().find(|l| !l.trim().is_empty())?;
    let t = first.trim();
    let h = t.strip_prefix("# ").unwrap_or(t).trim();
    if h.is_empty() {
        None
    } else {
        Some(h.chars().take(60).collect())
    }
}

// 解析 --project：给了就用；没给走 .tba/project 绑定。
// 两者都没有就报错——绝不猜项目，猜错会把任务领到别的项目里。
// events 和对外参数都只使用 Teambition task_id。
fn display_task_id(_store: &Store, task_id: &str) -> String {
    task_id.to_string()
}

// 目标只接受 task_id 或本地 aN；不做旧 clm/claim_id 反查。
fn resolve_task_target(store: &Store, target: &str) -> Result<String, String> {
    let s = target.trim();
    if s.is_empty() { return Err("任务 id 不能为空".into()); }
    if let Some(task_id) = task_id_for_agent_tag(store, s) { return Ok(task_id); }
    Ok(s.to_string())
}

// 无 --tag 派活时保护「next_agent_tag -> task_new_fresh」整段，避免并发撞号。
fn acquire_tag_map_lock(store: &Store) -> Result<crate::store::MemoryLock, String> {
    let path = store.root.join(".tag-map.lock");
    let mut last = String::new();
    for _ in 0..10 {
        match store.try_lock_path(&path, "tag-map 分配") {
            Ok(lock) => return Ok(lock),
            Err(e) => {
                last = e;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
    Err(last)
}

// ask 省略 task_id 时从 DSH 会话上下文解析目标：子代理靠投影身份拿 aN 再查 tag-map，
// lead 靠会话 + 项目读 lead-sessions 绑定。两路都只读，绝不新建 task。
fn session_projection_file(dir: &std::path::Path, sid: &str) -> Option<std::path::PathBuf> {
    let bare = sid.strip_prefix("session-").unwrap_or(sid);
    [
        dir.join(format!("{sid}.json")),
        dir.join(format!("session-{bare}.json")),
        dir.join(format!("{bare}.json")),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

// Some(Ok(task_id)) = 当前会话是子代理；Some(Err) = 子代理但没绑定；None = 不是子代理。
fn subagent_task_for_session(
    store: &Store,
    projection_dir: &std::path::Path,
    sid: &str,
) -> Option<Result<String, String>> {
    let file = session_projection_file(projection_dir, sid)?;
    let text = std::fs::read_to_string(file).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let label = v.pointer("/record/rows/subagent/val/identity/label")?.as_str()?;
    let tag = tag_prefix_of_title(label)?;
    let child_task = store.tag_binding_for_child_session(tag, sid).and_then(|b| {
        let id = b.task_id.trim();
        if id.is_empty() { None } else { Some(id.to_string()) }
    }).or_else(|| task_id_for_agent_tag_for_session(store, tag, sid));
    Some(child_task.ok_or_else(|| {
        format!("当前子代理 {tag} 没有 task_id 绑定：请显式 tba ask <task_id> -q \"...\"")
    }))
}

fn implicit_ask_target(store: &Store) -> Result<String, String> {
    let sid = std::env::var("DSH_SESSION_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let cwd = std::env::current_dir().ok()?.to_string_lossy().to_string();
            bridge_session_id(&store.root, &cwd).ok()
        })
        .ok_or_else(|| "ask 省略 task_id 时拿不到当前会话（DSH_SESSION_ID 未设置且 bridge 不可用）".to_string())?;
    if let Some(target) = subagent_task_for_session(store, &agent_map_cache_dir(), &sid) {
        return target;
    }
    let project = resolve_project(None, None)?;
    lead_task_id_for_session(store, &project, &sid).ok_or_else(|| {
        format!("当前会话 {sid} 没有 lead task 绑定：先跑 tba lead start \"主题\"，或显式给 task_id")
    })
}

fn resolve_project(project: Option<&str>, name: Option<&str>) -> Result<String, String> {
    if let Some(p) = project.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(p.to_string());
    }
    // 没绑定项目但用户已给名字：建/复用 + 初始化 + 写绑定，一条命令做完。
    if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
        let dir = std::env::current_dir().map_err(|e| format!("拿不到当前目录: {e}"))?;
        let r = crate::create::create(&crate::store::Store::new(), &dir, n, None)?;
        print!("{}", crate::ops::tasklist_guidance(&r.project_id, &r.tasklists, true));
        return Ok(r.project_id);
    }
    match read_project_binding() {
        Some(b) => Ok(b),
        None => Err(
            "没指定项目，当前目录也没绑定。先 `tba ensure-project --dry-run` 看候选项目名、\
             让用户挑一个再 `--name`，或加 --project <id>"
                .to_string(),
        ),
    }
}

// loopback 控制端点的派活入口：跟 CLI `task sub` 共用 project 解析、task_new、
// post_dispatch_request 三步；显式 tag 由 task_new 自身按 tag-map 复用，重复派活不建第二份任务。
pub(crate) fn task_sub_from_control(
    store: &Store,
    tag: &str,
    title: &str,
    brief: &str,
    project: Option<&str>,
    session_id: Option<&str>,
) -> Result<TaskRef, String> {
    let tag = tag.trim();
    if !is_agent_tag(tag) {
        return Err(format!("tag 必须是 aN（a1/a2/…），收到「{tag}」"));
    }
    let title = title.trim();
    let brief = brief.trim();
    if title.is_empty() || brief.is_empty() {
        return Err("title 和 brief 都不能为空".to_string());
    }
    if read_project_binding().is_none() {
        return Err("当前工作区未配置 tba（.tba/project 无数据），dispatch 不更新 Teambition；先跑 tba create 配置项目".to_string());
    }
    let project_id = match project.map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => resolve_project(None, Some(name))?,
        None => resolve_project(None, None)?,
    };
    let created = task_new_for_session(store, &project_id, title, brief, tag, session_id)?;
    if let Err(e) = post_dispatch_request_for_session(
        &store.root, &created.tag, &created.task_id, &created.title, session_id,
    ) {
        // 任务与 brief 已落盘，bridge 自动激活失败只告警：仍返回 task_id 供手动补派。
        eprintln!("⚠ task-sub 自动派活失败（{e}）：任务已建 {}", created.task_id);
    }
    Ok(created)
}

// 每条回复打印给 agent 看。常驻监听的 stdout 被重定向到 feed 文件，
// 前台等待者按偏移读新增内容，读到就退出唤醒会话。
// 返回 true = 用户回 1 收尾，监听到此为止。
fn print_outcome(o: &WaitOutcome, cfg: &Config) -> bool {
    match o {
        WaitOutcome::Replied {
            claim: c,
            replies,
            action,
            body,
            waited_secs,
        } => {
            if *action == ReplyAction::Closed {
                println!(
                    "收到回复 1（等了 {waited_secs} 秒）。任务「{}」已收尾：「{}」+ 看板列「{}」。",
                    c.task_name, STAGE_CLOSED, cfg.tasklist_closed
                );
            } else {
                println!(
                    "收到回复（等了 {waited_secs} 秒）。任务「{}」已回到「{}」+ 看板列「{}」。",
                    c.task_name, STAGE_DOING, cfg.tasklist_claim
                );
            }
            // 结构化标记：USER_REPLY=1 只在「用户回 1、任务已收尾」时打。
            // 其余 action 只是收到一条回复、任务没动，绝不能打 1（会被 agent
            // 误读成收尾确认）。`ask` 前台 exit 0 也只是起了监听，不是回复。
            let num = action.num().map(|n| n.to_string()).unwrap_or_else(|| "-".into());
            println!("USER_REPLY={}", if *action == ReplyAction::Closed { "1" } else { "noted" });
            println!("reply={num} action={} text={:?}", action.tag(), body);
            println!("\n---- 你的回复 ----");
            for r in replies {
                println!("[用户回复] [{}] {}\n{}", r.created, r.author, r.text);
            }
            println!();
            match action {
                ReplyAction::Closed => {
                    println!("已收尾，停。别再跑 done/close。");
                }
                ReplyAction::Summarize => {
                    println!(
                        "用户要求先把这次的经验写进项目记忆：\n  tba memory --append --section 踩坑 \"...\"\n写完再进待回复：\n  tba ask {} --done",
                        c.task_id
                    );
                }
                ReplyAction::Custom(n) => {
                    println!("用户说有问题，选了你自定义的选项 {n}，按你在问题里写的语义执行。干完汇报。");
                    if !c.question.trim().is_empty() {
                        println!("\n---- 本次问题（选项 {n} 的含义） ----\n{}", c.question);
                    }
                }
                ReplyAction::Free => {
                    println!("用户没回有效数字（含废弃的 0），按原文理解。干完汇报。");
                }
            }
            let _ = std::io::stdout().flush();
            *action == ReplyAction::Closed
        }
        WaitOutcome::Noted {
            claim: c,
            replies,
            waited_secs,
        } => {
            // 执行中收到的用户原话。任务状态一个字没动，交给 agent 判断。
            println!(
                "常驻监听 {} 秒后，收到你在【执行中】发来的回复（任务「{}」状态未改动）。",
                waited_secs, c.task_name
            );
            let num = replies
                .iter()
                .rev()
                .find_map(|r| parse_reply_num(r))
                .map(|n| n.to_string())
                .unwrap_or_else(|| "-".into());
            println!("USER_REPLY=noted");
            println!("reply={num} action=noted");
            println!("\n---- 你的回复 ----");
            for r in replies {
                println!("[用户回复] {r}\n");
            }
            println!(
                "已记进 `tba events`。常驻监听继续挂着（执行中也不停，直到你回 1）；\n\
                 处理完这一轮再挂一条 `tba wait {}` 等下一条回复，别等干完才 ask。",
                c.task_id
            );
            let _ = std::io::stdout().flush();
            false
        }
        _ => true,
    }
}

// 常驻监听本体（`--listen`）。只有用户回 1 / 别处收尾才退出；
// 其余回复交给 emit 打印后继续轮询，执行中窗口的发言也不会漏。
//
// 退出码约定（agent 靠这个决定下一步，不要改）：
//   正常返回 = 监听结束（已收尾），正文已打印
//   2        = --once 单轮超时（默认 540 秒），接着跑 tba wait 即可
//   3        = 用户在网页上手动收尾了，停
fn run_wait_block(
    store: &Store,
    claim_id: &str,
    timeout: Option<u64>,
    interval: Option<u64>,
    forever: bool,
    listen: bool,
) -> Result<(), String> {
    let cfg = store.load_config();
    // 命令行参数优先，没给就用配置里的（data/config.toml，GUI 设置页也能改）。
    // 无论来源都夹一次下限：0 或 3 秒会让轮询变成忙等，把接口打爆。
    let t = timeout
        .unwrap_or(cfg.wait_timeout_secs)
        .max(crate::config::MIN_WAIT_TIMEOUT_SECS);
    let iv = interval
        .unwrap_or(cfg.wait_interval_secs)
        .max(crate::config::MIN_WAIT_INTERVAL_SECS);
    let outcome = wait(store, claim_id, t, iv, forever, |o| {
        let closed = print_outcome(o, &cfg);
        // 常驻监听只有收尾才停；--once 老路径收到一条就返回。
        !listen || closed
    })?;
    match outcome {
        // 回复已由 emit 逐条打印到 feed，这里不重复打。
        WaitOutcome::Replied { .. } | WaitOutcome::Noted { .. } => Ok(()),
        WaitOutcome::Timeout {
            claim: c,
            waited_secs,
        } => {
            // 进行中态（等手动收尾）vs 待回复态（等评论），提示要分开。
            let where_ = if c.stage_to == STAGE_WAIT {
                format!("「{}」+ 看板列「{}」", STAGE_WAIT, cfg.tasklist_wait)
            } else {
                format!("「{}」+ 看板列「{}」", STAGE_DOING, cfg.tasklist_claim)
            };
            println!(
                "等了 {waited_secs} 秒还没回复。任务「{}」仍在{where_}，球在你那边。",
                c.task_name
            );
            println!(
                "继续等就再跑一次: tba wait {}\n\
                 （退出码 2 = --once 单轮到点，不是失败；常驻模式不会超时。）",
                c.task_id
            );
            // 退出码 2 = 超时（没回复/没收尾），agent 据此再等一轮。
            std::process::exit(2);
        }
        WaitOutcome::Gone {
            claim: c,
            stage,
            waited_secs,
        } => {
            println!(
                "等了 {waited_secs} 秒，任务「{}」在别处被收尾了（{stage}），不再等。",
                c.task_name
            );
            std::process::exit(3);
        }
    }
}

// 回复监听已由 tba serve 的 WatchAggregator 统一托管（见 aggregator.rs）。
// 旧的 per-claim detached `wait --listen` 进程已退役。

// 简报写入已移到 `task_new()`：tba_dispatch 走控制端点复用它，把完整简报写到
// data/briefs/<task_id>.md；Teambition 备注回归纯报告槽。tba sub --tag 派活分支已删除。

const SUB_LOCK_RETRIES: u32 = 3;
const SUB_LOCK_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(200);

// 抢锁失败时做有界重试：并发启动时后一个 sub 可能先读到空/过期 PID，
// 等前一个写完 PID 并退出后才能识别接管。只在失败分支重试，不提前写 PID、不删 .lock。
fn acquire_sub_lock<F, S>(
    store: &Store,
    lock_path: &std::path::Path,
    pid_path: &std::path::Path,
    key: &str,
    mut kill_old: F,
    mut sleep: S,
) -> Result<crate::store::MemoryLock, String>
where
    F: FnMut(&std::path::Path) -> bool,
    S: FnMut(std::time::Duration),
{
    let mut last_err = String::new();
    for attempt in 0..=SUB_LOCK_RETRIES {
        if kill_old(pid_path) {
            eprintln!("tba sub：已停掉同工作区的旧监听（{key}）。");
            sleep(std::time::Duration::from_millis(300));
        }
        match store.try_lock_path(lock_path, "tba sub 监听") {
            Ok(l) => return Ok(l),
            Err(e) => {
                last_err = e;
                if attempt < SUB_LOCK_RETRIES {
                    sleep(SUB_LOCK_RETRY_DELAY);
                }
            }
        }
    }
    Err(last_err)
}

// serve_start 启动监听时把当前 DSH 进程 PID 放进环境变量。只有这一 host 拉起的
// tba sub 会拿到标记；监听自己检测 host 消失后退出，不碰别的 DSH 实例/工作区。
fn dsh_host_pid() -> Option<u32> {
    let raw = std::env::var("TBA_DSH_HOST_PID").ok()?;
    let pid = raw.trim().parse::<u32>().ok()?;
    (pid > 0).then_some(pid)
}

#[cfg(windows)]
extern "system" {
    fn OpenProcess(
        desired_access: u32,
        inherit_handle: i32,
        process_id: u32,
    ) -> *mut std::ffi::c_void;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    fn WaitForSingleObject(handle: *mut std::ffi::c_void, milliseconds: u32) -> u32;
}

#[cfg(windows)]
fn process_is_alive(pid: u32) -> bool {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x0000_1000;
    const WAIT_OBJECT_0: u32 = 0;
    const ERROR_INVALID_PARAMETER: i32 = 87;
    unsafe {
        let handle = OpenProcess(
            SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if handle.is_null() {
            // PID 不存在（87）才判死；拒绝访问时宁可继续等，避免误退出。
            return std::io::Error::last_os_error().raw_os_error() != Some(ERROR_INVALID_PARAMETER);
        }
        let signaled = WaitForSingleObject(handle, 0) == WAIT_OBJECT_0;
        CloseHandle(handle);
        !signaled
    }
}

#[cfg(not(windows))]
fn process_is_alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

fn dsh_host_gone() -> bool {
    dsh_host_pid().map(|pid| !process_is_alive(pid)).unwrap_or(false)
}

// 把大轮询间隔切成 1 秒小睡：host 一退出就尽早结束，不必等满一个轮询周期。
// 返回 true 表示本监听该退出。
fn sleep_watching_dsh_host(secs: u64) -> bool {
    for _ in 0..secs {
        if dsh_host_gone() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    dsh_host_gone()
}

fn clear_own_pid_file(pid_path: &std::path::Path) {
    if let Ok(s) = std::fs::read_to_string(pid_path) {
        if s.trim().parse::<u32>().ok() == Some(std::process::id()) {
            let _ = std::fs::remove_file(pid_path);
        }
    }
}

/// tba sub 启动路径专用：确保当前会话的 lead 任务，绝不无条件新建。
/// 沿用既有判断：subagent_watch 先用 has_lead_task_for_session 决定要不要归档活动任务；
/// bind_lead_task_id_checked 命中本会话绑定且远端还是未关闭的 lead 就复用，
/// 只有绑定失效/任务已关闭才重建。标题统一由 lead_title() 生成 `lead: <DSH_SESSION_ID>`，
/// 不走 `lead start`，也绝不把主题、项目名或 agent 名写进标题。
/// sub 启动会话 id：env 优先；serve job 偶发不带 DSH_SESSION_ID 时按 cwd 问 bridge。
/// 两处都没有就报错，绝不让 lead_title() 回退 "lead: unknown"。
fn resolve_sub_startup_session_id(store: &Store) -> Result<String, String> {
    if let Ok(s) = std::env::var("DSH_SESSION_ID") {
        let s = s.trim();
        if !s.is_empty() { return Ok(s.to_string()); }
    }
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();
    crate::ops::bridge_session_id(&store.root, &cwd).map_err(|e| {
        format!("DSH_SESSION_ID 未设置且 bridge 取 sessionId 失败（{e}）：tba sub 需要会话 id 才能生成 lead: <session id> 标题（请用 serve_start 启动监听）")
    })
}

fn ensure_lead_task_for_sub_startup(store: &Store, project_id: &str) -> Result<(String, bool), String> {
    // 解析到的 sid 写回本进程 env：has_lead_task_for_session / bind_lead_task_id /
    // normalize_lead_for_sub_startup 内部都按当前会话读同一个权威 sid。
    let sid = resolve_sub_startup_session_id(store)?;
    if std::env::var("DSH_SESSION_ID").map(|s| s.trim().is_empty()).unwrap_or(true) {
        std::env::set_var("DSH_SESSION_ID", &sid);
    }
    let (lead_task_id, created) = bind_lead_task_id_checked(store, project_id)?;
    // 复用已有 lead 时，历史任务可能残留 lead:fin: 标题或已被批量收尾到终态；
    // 统一规整为「进行中」+「进行中」列 + 干净标题，再交给监听循环。
    if let Err(e) = crate::ops::normalize_lead_for_sub_startup(store, project_id, &lead_task_id) {
        eprintln!("tba sub：lead 任务规整失败（{lead_task_id}）：{e}");
    }
    eprintln!(
        "tba sub：lead 任务 {lead_task_id}{}",
        if created { "（新建）" } else { "（已校验远端并复用）" }
    );
    Ok((lead_task_id, created))
}

// tba sub --lead N：在 lead 任务就绪后把完整绑定写到 mortis-lead MMKV。
// 绑定失败只告警，不阻断 sub 原有监听/派活流程。
fn bind_lead_session(store: &Store, n: u32, project_id: &str, task_id: &str) -> Result<String, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let cwd_text = cwd.to_string_lossy().to_string();
    let session = resolve_sub_startup_session_id(store)?;
    let project = store
        .load_projects_cache()
        .into_iter()
        .find(|(pid, _)| pid == project_id)
        .map(|(_, name)| name)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| project_id.to_string());
    // MMKV 与 tasks.json 必须同时指向同一个 lead task，不能各写各的。
    crate::ops::write_lead_task_binding_for_session(store, &session, project_id, task_id)?;
    crate::mortis_binding::write_binding(n, &session, &cwd_text, &project, task_id)?;
    Ok(session)
}

// 裸 `tba sub` 的常驻监听：只做队列维护（绑定 lead 任务 / 归一化未完成列 /
// 把已完成态移入列5），不再领单条任务，也不再给主会话发 task-ready wake。
// 回 9 的汇总 wake 由 aggregator 统一发，别在这里重复。
fn subagent_watch(
    store: &Store,
    project_id: &str,
    mortis_ws: bool,
    lead: Option<u32>,
) -> Result<(), String> {
    // 固定间隔：裸命令最短，不塞轮询开关。
    let iv = store.load_config().wait_interval_secs.max(5);
    let agent = current_agent();
    // 单例锁按「工作区 cwd 哈希 + agent」命名：不同工作区各挂各的 sub，互不干扰。
    // 先清场：读锁文件里的旧 PID，是同工作区 tba sub 就杀掉，再抢锁占坑。
    let sub_dir = store.root.join("sub");
    if let Err(e) = std::fs::create_dir_all(&sub_dir) {
        return Err(format!("创建 tba sub 锁目录失败: {e}"));
    }
    let key = crate::ops::sub_key(&agent);
    let lock_path = sub_dir.join(format!("{key}.lock"));
    let pid_path = sub_dir.join(format!("{key}.pid"));
    let _lock = match acquire_sub_lock(
        store,
        &lock_path,
        &pid_path,
        &key,
        kill_old_sub_by_pid,
        std::thread::sleep,
    ) {
        Ok(l) => l,
        Err(e) => {
            // 有界重试后仍被占：不误杀、不删锁，打印最后一次抢锁错误再退出。
            eprintln!("tba sub：本工作区已有监听且无法接管（重试 {SUB_LOCK_RETRIES} 次仍失败：{e}），退出。要重挂先停掉旧的。");
            return Ok(());
        }
    };
    // 把本进程 PID 写进独立 .pid 文件，供下一个 sub 抢占时识别。
    // 不能写 .lock：LockFileEx 独占，别的句柄连读都被拒。
    let _ = std::fs::write(&pid_path, std::process::id().to_string());
    eprintln!(
        "tba sub 常驻监听已挂上：项目 {project_id} · 每 {iv} 秒维护一次队列（绑定 lead 任务 / 归一化未完成列 / 收尾已完成列）；不领单条任务、不发 task-ready wake。"
    );
    // 先解析会话 id（env 优先、缺失问 bridge）。没有 sid 就不归档、不建 lead，
    // 只保持监听并明确打印 NONE，绝不产生 lead: unknown。
    let session_ready = match resolve_sub_startup_session_id(store) {
        Ok(sid) => {
            if std::env::var("DSH_SESSION_ID").map(|s| s.trim().is_empty()).unwrap_or(true) {
                std::env::set_var("DSH_SESSION_ID", &sid);
            }
            true
        }
        Err(e) => {
            println!("lead_task_id: NONE");
            eprintln!("tba sub：解析会话 id 失败（继续监听）：{e}");
            false
        }
    };
    if session_ready {
        // 启动顺序：先判断当前会话是否已有 lead task；没有才把活动任务批量挪到已完成列。
        // 不按 session_id 过滤旧会话任务，也不再走旧会话快照后台线程。
        if crate::ops::has_lead_task_for_session(store, project_id) {
            eprintln!("tba sub：当前会话已有 lead task，跳过活动任务挪列。");
        } else {
            eprintln!("tba sub：当前会话没有 lead task，先把进行中/待回复/已解决任务挪到「已完成」列（不改状态）。");
            for m in crate::ops::archive_active_tasks_to_closed_list(store, project_id) {
                if !m.trim().is_empty() { eprintln!("tba sub：{m}"); }
            }
        }
        // 再绑定/创建当前会话的 lead task，并把 task_id 明确打印出来。
        match ensure_lead_task_for_sub_startup(store, project_id) {
            Ok((lead_task_id, _created)) => {
                println!("lead_task_id: {lead_task_id}");
                if let Some(n) = lead {
                    match bind_lead_session(store, n, project_id, &lead_task_id) {
                        Ok(sid) => println!("lead{n} 已绑定会话 {sid}"),
                        Err(e) => eprintln!("警告：lead{n} 绑定失败（{e}），继续 sub 流程"),
                    }
                }
            }
            Err(e) => {
                println!("lead_task_id: NONE");
                eprintln!("tba sub：确保 lead 任务失败（继续监听）：{e}");
            }
        }
    }
    for m in normalize_unfinished_lists(store, project_id) {
        if !m.trim().is_empty() { eprintln!("tba sub：{m}"); }
    }
    for m in close_done_tasks_to_closed_list(store, project_id) {
        if !m.trim().is_empty() { eprintln!("tba sub：{m}"); }
    }
    // refresh_agents_at 只读写文件、不打印；失败也忽略，绝不挡住监听。
    if let Ok(cwd) = std::env::current_dir() {
        let _ = crate::ops::refresh_agents_at(&cwd, &crate::ops::entry_cmd(store), false);
    }

    // sink 多源：TB 评论监听从 serve 迁到 sub；mortis WS 源按需启动。
    let sink_alive = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    {
        let tb_store = store.clone();
        let tb_alive = sink_alive.clone();
        std::thread::spawn(move || crate::aggregator::run_aggregator(tb_store, tb_alive));
    }
    if mortis_ws {
        crate::mortis_ws::spawn(store.clone(), sink_alive.clone());
    }

    loop {
        if dsh_host_gone() {
            eprintln!("tba sub：宿主 DSH 已退出，停止本工作区监听。");
            clear_own_pid_file(&pid_path);
            sink_alive.store(false, std::sync::atomic::Ordering::Relaxed);
            break;
        }
        // 心跳超时回收已取消：不再刷心跳，也不再 sweep 回滚 running 任务。
        // 用户把活动任务拖进列4/5 = 明确收尾：同步状态 + 清等待/唤醒握手。
        for m in reap_external_done(store) {
            if !m.trim().is_empty() { eprintln!("tba sub：{m}"); }
        }
        // 不再领单条任务、不再发 task-ready wake；派活由主会话处理，回 9 汇总由 aggregator 发。
        if sleep_watching_dsh_host(iv) {
            eprintln!("tba sub：宿主 DSH 已退出，停止本工作区监听。");
            clear_own_pid_file(&pid_path);
            sink_alive.store(false, std::sync::atomic::Ordering::Relaxed);
            break;
        }
    }
    Ok(())
}

// 通用能力的命令行入口。全是本地文件操作，不联网、不需要 token。
//
// 输出原则跟项目 skill 一致：list 只给「名字 + 一句话」，正文靠 show 或直接给名字
// 单独读——免得 agent 为了找一条命令把五份长文全塞进上下文。
fn cap_cmd(
    store: &Store,
    action: &str,
    name: Option<&str>,
    summary: Option<&str>,
    body: Option<&str>,
    off: bool,
    always: Option<bool>,
) -> Result<String, String> {
    use crate::caps::{self, Cap};

    let read_body = |src: Option<&str>| -> Result<Option<String>, String> {
        match src {
            None => Ok(None),
            Some("-") => {
                let mut s = String::new();
                std::io::stdin()
                    .read_to_string(&mut s)
                    .map_err(|e| format!("读 stdin 失败: {e}"))?;
                Ok(Some(s))
            }
            Some(p) => std::fs::read_to_string(p)
                .map(Some)
                .map_err(|e| format!("读 {p} 失败: {e}")),
        }
    };

    match action {
        "list" | "ls" => {
            let all = caps::list(store);
            if all.is_empty() {
                return Ok(
                    "还没有通用能力。用 `tba cap add <名字> --summary \"...\" --body <文件>` 加一条，\n\
                     或 `tba cap restore` 把内置的恢复回来。"
                        .to_string(),
                );
            }
            let on = all.iter().filter(|c| c.on).count();
            let w = all
                .iter()
                .map(|c| c.name.chars().count())
                .max()
                .unwrap_or(4)
                .max(4);
            let mut out = format!("通用能力 {} 条（启用 {}）\n", all.len(), on);
            for c in &all {
                out.push_str(&format!(
                    "  [{}] {:w$}  {}{}{}\n",
                    if c.on { "开" } else { "关" },
                    c.name,
                    if c.always { "【常驻】" } else { "" },
                    c.summary,
                    if c.builtin { "" } else { "（自定义）" },
                    w = w
                ));
            }
            out.push_str("\n读正文: tba cap <名字>");
            out.push_str("\n常驻 = 开工文案里会标出来（给动手前就得知道的红线用）");
            out.push_str(&format!("\n文件: {}", caps::path(store).display()));
            Ok(out)
        }
        "path" => Ok(caps::path(store).display().to_string()),
        "add" | "set" | "edit" => {
            let n = name.ok_or("要指定能力名：tba cap add <名字> --summary \"...\"")?;
            caps::check_name(n)?;
            let old = caps::get(store, n);
            let new_body = read_body(body)?;
            let existed = old.is_some();
            let cap = Cap {
                name: n.trim().to_string(),
                summary: summary
                    .map(|s| s.to_string())
                    .or_else(|| old.as_ref().map(|c| c.summary.clone()))
                    .unwrap_or_default(),
                on: !off,
                builtin: old.as_ref().map(|c| c.builtin).unwrap_or(false),
                // 不给 --always/--no-always 就保留原值（新建默认 false）。
                always: always
                    .or_else(|| old.as_ref().map(|c| c.always))
                    .unwrap_or(false),
                body: new_body
                    .or_else(|| old.as_ref().map(|c| c.body.clone()))
                    .unwrap_or_default(),
            };
            let msg = caps::upsert(store, cap)?;
            // 编辑时 upsert 保留原开关（用户可能特意关过），要关得显式说。
            if existed && off {
                caps::set_on(store, n, false)?;
            }
            Ok(msg)
        }
        "rm" | "del" | "remove" => caps::remove(
            store,
            name.ok_or("要指定能力名：tba cap rm <名字>")?,
        ),
        "on" | "off" => caps::set_on(
            store,
            name.ok_or("要指定能力名：tba cap on|off <名字>")?,
            action == "on",
        ),
        "restore" => caps::restore(store, name),
        "show" | "get" => {
            let n = name.ok_or("要指定能力名：tba cap show <名字>")?;
            let c = caps::get(store, n)
                .ok_or_else(|| format!("没有这个能力: {n}（tba cap list 看有哪些）"))?;
            Ok(c.body)
        }
        other => {
            // `tba cap shot` 直接读正文：少打一个 show，agent 更省事。
            if name.is_none() {
                if let Some(c) = caps::get(store, other) {
                    return Ok(c.body);
                }
            }
            Err(format!(
                "未知动作: {other}（可选 list | show | add | edit | rm | on | off | restore | path，\
                 或直接给能力名）"
            ))
        }
    }
}

// `ensure-project --dry-run` / `tba create --dry`：只报候选，不建、不写绑定。
//
// 目的很具体：建项目前得先知道这个仓库该叫什么。目录名经常不可靠
// （可能叫 code / tmp / TBHub），所以扫 git remote、构建清单、子目录里的项目，
// 把候选连同来源列出来，由用户拍板。
// 扫与标注共用 create::scan，窗口「接入项目」页看到的是同一份数据。
fn print_name_candidates(store: &Store, given: Option<&str>, project: Option<&str>) {
    let dir = std::env::current_dir().unwrap_or_default();
    println!("扫描目录: {}", dir.display());
    let rows = crate::create::scan(store, &dir, given);
    if rows.is_empty() {
        println!("没找到可用的名字线索：没有 git remote，也没有 Cargo.toml / package.json 这类清单。");
        println!("直接问用户要一个项目名，再跑 `tba create --name \"<名字>\" --go`。");
        return;
    }
    if let Some(p) = project.map(str::trim).filter(|s| !s.is_empty()) {
        println!("指定项目 id: {p}（dry-run 不校验）");
    }
    println!("\n候选项目名（把这份原样交给用户拍板，不要自己挑）：");
    print_name_rows(&rows);
    println!("\n用户选定后：tba create --name \"<选定的名字>\" --go");
    println!("（--go 会顺手写 MCP 配置并当场领一条任务；不加就只建项目）");
    println!("以上只是列候选：没有创建项目，也没有改本地绑定。");
}

fn print_name_rows(rows: &[crate::create::Row]) {
    for (i, r) in rows.iter().enumerate() {
        println!("  {}. {}\t来源: {}\t{}", i + 1, r.name, r.source, r.mark);
    }
}

/// `tba create` 的交互拍板。返回用户选中的项目名。
/// 非交互（agent 管道调用、stdin 不是终端）时不阻塞，直接报错让 agent 去问用户。
fn pick_name_interactive(rows: &[crate::create::Row]) -> Result<String, String> {
    use std::io::IsTerminal;
    if !std::io::stdin().is_terminal() {
        return Err(
            "没有终端可以选号。把上面的候选原样交给用户拍板，再跑 \
             `tba create --name \"<选定的名字>\" --go`。没有创建项目。"
                .to_string(),
        );
    }
    print!("\n输入编号（1..{}）或直接输入项目名，回车 = 取消: ", rows.len());
    std::io::stdout().flush().ok();
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| format!("读取输入失败: {e}"))?;
    let t = line.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("q") {
        return Err("已取消，没有创建项目。".to_string());
    }
    if let Ok(n) = t.parse::<usize>() {
        if n == 0 {
            return Err(format!("编号从 1 开始（1..{}），没有创建项目。", rows.len()));
        }
        return rows
            .get(n - 1)
            .map(|r| r.name.clone())
            .ok_or_else(|| format!("编号超出范围（1..{}），没有创建项目。", rows.len()));
    }
    Ok(t.to_string())
}

/// MCP server 默认关闭：profile 里的 mcp-tba 已禁用，源码这层兜底。
/// 只有显式设置 TBA_ENABLE_MCP=1 才启动 serve；CLI 参数保持原样。
const MCP_DISABLED_MESSAGE: &str =
    "MCP 已禁用，请从 profile 移除 mcp-tba；如确需临时启用，设置 TBA_ENABLE_MCP=1";

fn mcp_serve_enabled(flag: Option<&str>) -> bool {
    flag == Some("1")
}

/// 给别的 agent 客户端手贴用的片段。command 同样用 exe 绝对路径：
/// 宿主进程常常没刷新 PATH，裸 `tba.exe` 会起不来。
/// 走 serde_json 生成，Windows 路径里的反斜杠才会正确转义。
fn mcp_snippet() -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "mcpServers": {
            "tba": { "command": mcp_command(), "args": ["serve"] }
        }
    }))
    .unwrap_or_else(|_| "{}".to_string())
}

/// MCP 配置里的 command 用装在正式位置的 exe 绝对路径。
/// 从 cargo target 跑开发版时别把调试 exe 写进宿主配置。
fn mcp_command() -> String {
    match std::env::current_exe() {
        Ok(p) => {
            let in_target = p
                .parent()
                .and_then(|d| d.file_name())
                .map(|n| n == "debug" || n == "release")
                .unwrap_or(false);
            if !in_target {
                return p.display().to_string();
            }
            if let Ok(home) = std::env::var("USERPROFILE") {
                let installed = std::path::Path::new(&home).join("tba").join("tba.exe");
                if installed.exists() {
                    return installed.display().to_string();
                }
            }
            p.display().to_string()
        }
        Err(_) => "tba.exe".to_string(),
    }
}

/// 把 tba 合并进 WorkBuddy 的 mcp.json。只动 mcpServers.tba，别的不碰。
fn mcp_install() -> Result<String, String> {
    let home = std::env::var("USERPROFILE")
        .map(std::path::PathBuf::from)
        .map_err(|e| format!("拿不到 USERPROFILE: {e}"))?;
    let path = home.join(".workbuddy-ai").join("mcp.json");
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let mut root: serde_json::Value = if old.trim().is_empty() {
        serde_json::json!({ "mcpServers": {} })
    } else {
        serde_json::from_str(&old).map_err(|e| format!("{} 不是合法 JSON: {e}", path.display()))?
    };
    if !root.is_object() {
        return Err(format!("{} 顶层不是对象", path.display()));
    }
    let servers = root
        .as_object_mut()
        .unwrap()
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}));
    if !servers.is_object() {
        return Err(format!("{} 的 mcpServers 不是对象", path.display()));
    }
    servers.as_object_mut().unwrap().insert(
        "tba".to_string(),
        serde_json::json!({ "command": mcp_command(), "args": ["serve"] }),
    );
    std::fs::create_dir_all(path.parent().unwrap())
        .map_err(|e| format!("建目录失败: {e}"))?;
    let text = serde_json::to_string_pretty(&root).unwrap_or_default();
    std::fs::write(&path, text).map_err(|e| format!("写 {} 失败: {e}", path.display()))?;
    Ok(format!(
        "已写入 {}（command 是 exe 绝对路径，不依赖 PATH 刷新）\n\
         MCP 对【当前会话】不生效：下次会话或重载后，在连接器管理页找到 tba 点「信任」启用。\n\
         其他 agent 的配置片段：跑 `tba mcp` 查看。",
        path.display()
    ))
}

/// 起双击用的窗口（GUI 子系统，不会带出控制台黑框）。
fn launch_gui(exe: &str) -> Result<String, String> {
    let gui = std::path::Path::new(exe)
        .parent()
        .ok_or_else(|| "取不到 exe 所在目录".to_string())?
        .join("tbagui.exe");
    if !gui.exists() {
        return Err(format!("找不到 {}（安装包不完整，重装 tba）", gui.display()));
    }
    std::process::Command::new(&gui)
        .spawn()
        .map_err(|e| format!("起窗口失败: {e}"))?;
    Ok(gui.display().to_string())
}

/// 第一次会话的设备接入：只装/查，不碰项目和任务队列。
/// 状态行前缀固定，agent 照着读就行，不用猜哪句是人话哪句是结论。
/// 刻意不联网：token 还没填的时候联网只会报一堆无关错误。
fn onboard(store: &Store) -> Result<(), String> {
    let cfg = store.load_config();
    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "?".to_string());
    let cwd = std::env::current_dir().unwrap_or_default();
    let bound = cwd.join(".tba").join("project").exists();

    println!("[tba onboard] 设备接入（第一次会话）");
    println!("EXE       {exe}");
    println!("VERSION   {}", env!("CARGO_PKG_VERSION"));
    println!(
        "TOKEN     {}",
        if cfg.token().is_some() { "OK" } else { "MISSING" }
    );

    if cfg.token().is_none() {
        match launch_gui(&exe) {
            Ok(p) => {
                println!("GUI       LAUNCHED {p}");
                println!("\n请在打开的 TBA 窗口里自己填 Teambition token 并保存。\n\
                         不要代填、不要去改 data/config.toml。填完本次会话就停。");
            }
            Err(e) => {
                println!("GUI       FAILED {e}");
                println!("\n窗口没起来：把上面的错误原样报给用户，让他重装 tba 或手动打开 tbagui.exe。\n\
                         不要代填 token、不要改 data/config.toml。本次会话到此为止。");
            }
        }
    } else {
        println!("GUI       NOT_NEEDED");
    }

    println!("WORKSPACE {}", cwd.display());
    println!("BINDING   {}", if bound { "OK" } else { "NONE" });

    // 沿用 C 决策：tba 只自动写 WorkBuddy AI 一家，别家由当前客户端的 agent 自己合并片段。
    match mcp_install() {
        Ok(msg) => println!("\nMCP_AUTO  WorkBuddy AI 已就绪\n{msg}"),
        Err(e) => println!("\nMCP_AUTO  SKIP（{e}）"),
    }
    println!("\n===== MCP 片段（其他客户端合并 mcpServers.tba 这一项） =====");
    println!("{}", mcp_snippet());

    println!("\n===== 第一次会话到此为止 =====");
    println!("不建项目、不领任务、不读 .tba/。");
    println!("把上面的 tba 项合并进你自己客户端的 MCP 配置：先备份、只改这一项、读回校验。");
    println!("然后回报：改动位置 + 需要用户在连接器管理页点「信任」。");
    println!("MCP 只对【下一次会话】生效，本次会话用命令行即可。");
    println!("第二次会话用户说「开工 / tba go」时，直接跑不带参数的 `tba`：");
    println!("  有项目空间就领任务；没有就列候选名交用户拍板，再 `tba create --name \"<选定的>\" --go`。");
    Ok(())
}

/// 手动清当前 DSH lead 会话上下文：只发 bridge 请求，不改任务状态。
fn clear(store: &Store) -> Result<(), String> {
    post_clear_request(&store.root)?;
    println!("已请求清空当前 DSH lead 会话上下文");
    Ok(())
}

/// go 发现当前工作区没有对应 Teambition 项目时的引导/接入。
/// 用户已给名字（--name / --project）就一条龙建好并接着领；
/// 没给名字只列候选、交用户拍板，agent 不自己起名。
/// 有了名字（用户给的）就建/复用 + 初始化 + 写绑定 + 补 AGENTS.md + 写 MCP 配置，
/// 返回建好的 project id 和项目名。项目链接在 tasklist_guidance 里原样打出。
fn create_with_name(
    store: &Store,
    name: &str,
    project: Option<&str>,
) -> Result<(String, String), String> {
    use std::io::Write;
    let dir = std::env::current_dir().map_err(|e| format!("拿不到当前目录: {e}"))?;
    let r = crate::create::create(store, &dir, name, project)?;
    println!(
        "\n项目就绪: {}\t{}{}",
        r.project_id,
        r.project_name,
        if r.created { "（新建）" } else { "（复用）" }
    );
    if let Some(p) = &r.entry {
        println!("AGENTS.md 入口: {}", p.display());
    }
    print!("{}", crate::ops::tasklist_guidance(&r.project_id, &r.tasklists, true));
    // MCP 只对下一次会话准备：写失败不能挡住接入和领任务。
    match mcp_install() {
        Ok(msg) => println!("\n[MCP] {msg}"),
        Err(e) => eprintln!("[MCP] 写配置失败（不影响接入）：{e}"),
    }
    let _ = std::io::stdout().flush();
    Ok((r.project_id, r.project_name))
}

/// go/sub 发现当前工作区没有对应 Teambition 项目时的引导/接入。
/// 用户已给名字（--name / --project）就一条龙建好；
/// 没给名字只列候选交用户拍板，agent 不自己起名。
/// 返回 Some((project_id, project_name)) = 已建好，调用方决定接着领任务还是监听；
/// None = 已在 stdout 给出候选/收尾命令，调用方应结束本轮。
fn need_project_bootstrap(
    store: &Store,
    project: Option<&str>,
    name: Option<&str>,
) -> Result<Option<(String, String)>, String> {
    use std::io::IsTerminal;
    if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
        return create_with_name(store, n, project).map(Some);
    }
    // 显式给了 --project（绑定失效、线上没了）也当作用户已拍板：
    // 用该 id 复用/接入，不再问名字。
    if let Some(pid) = project.map(str::trim).filter(|s| !s.is_empty()) {
        // create() 先校验 name 非空；给了 --project 时 ensure_project 优先用 id，
        // 名字只是占位，不会拿去建项目。
        return create_with_name(store, pid, project).map(Some);
    }

    let dir = std::env::current_dir().unwrap_or_default();
    let rows = crate::create::scan(store, &dir, None);
    if rows.is_empty() {
        println!("当前工作区没有对应的 Teambition 项目，也没扫到候选名。");
        println!("问用户想要什么名字，再跑 `tba go --name \"<用户给的名字>\"` / `tba sub --name \"<名字>\"`。");
        println!("一条命令自动建项目 + 初始化 + 写绑定 + 领任务/监听，项目链接原样转给用户。");
        return Ok(None);
    }
    println!("当前工作区没有对应的 Teambition 项目。候选项目名（原样交给用户拍板，不要自己挑）：");
    print_name_rows(&rows);
    println!("用户点头后只跑：`tba go --name \"<选定的名字>\"` 或 `tba sub --name \"<选定的名字>\"`。");
    println!("一条命令自动建项目 + 初始化 + 写绑定 + 领任务/监听，项目链接原样转给用户。");
    let _ = std::io::stdout().flush();
    // 人自己在终端敲：就地选号，一次做完。
    if std::io::stdin().is_terminal() {
        let picked = pick_name_interactive(&rows)?;
        println!("\n已选项目名: {picked}");
        return create_with_name(store, &picked, None).map(Some);
    }
    Ok(None)
}



/// 自举下半段：名字已经由用户拍板，一条命令做完 create + MCP + 领任务。
/// 顺序上先写 MCP 再领任务：领任务可能 process::exit，得先把提示打出来。
fn finish_bootstrap(
    store: &Store,
    dir: &std::path::Path,
    name: &str,
    project: Option<&str>,
) -> Result<(), String> {
    let r = crate::create::create(store, dir, name, project)?;
    println!(
        "\n项目就绪: {}\t{}{}",
        r.project_id,
        r.project_name,
        if r.created { "（新建）" } else { "（复用）" }
    );
    println!("工作流状态: 7 个已补齐");
    println!("本地绑定: {}", r.binding.display());
    if let Some(p) = &r.entry {
        println!("AGENTS.md 入口: {}", p.display());
    }
    // 建/复用完就把项目链接和看板列结果给人。create() 已经自动补过 6 个中文列（含记忆），
    // 这里用它的结果，不再让 go() 查第二遍（guide_tasklists=false）。
    print!(
        "{}",
        crate::ops::tasklist_guidance(&r.project_id, &r.tasklists, true)
    );

    // MCP 只是给「下一次会话」准备：写失败不能挡住接入。
    match mcp_install() {
        Ok(msg) => println!("\n[MCP] {msg}"),
        Err(e) => eprintln!(
            "[MCP] 写配置失败（不影响接入）：{e}\n\
             下次跑 `tba mcp --install` 可重试；其他客户端用 `tba mcp` 看片段。"
        ),
    }

    println!("\n===== 领任务 =====");
    // 用刚建/复用出来的项目 id，别让 go() 去读 cwd 的 .tba/project：
    // `--dir <别的目录>` 时绑定写在 dir，进程 cwd 里根本没有。
    // create() 已经在 dir 写过入口文件，这里 write_entry=false，别再往 cwd 补一份。
    println!("\n===== 下一步 =====");
    println!("用 `tba task list --project {}` 查 task_id；派活走 `tba_dispatch({{tag,title,brief}})`，或 `tba sub` 裸监听。", r.project_id);
    println!("tba 不再自动领任务。");
    Ok(())
}

/// 无参数 + 没有 .tba/project 时的一次性自举卡。
/// 交互终端：就地选号，一次做完 create + MCP。
/// agent（stdin 不是终端）：候选原样交给用户拍板，给一条收尾命令，绝不自己起名。
fn auto_bootstrap(store: &Store) -> Result<(), String> {
    use std::io::IsTerminal;
    println!(
        "tba 是本机已安装的命令行工具（在 PATH 里）。直接执行它。\n\
         不要为了找它去搜 exe、不要验证路径。跑不通就把错误原样报给用户。\n"
    );
    let dir = std::env::current_dir().unwrap_or_default();
    println!("当前目录 {} 还没接入 Teambition 项目。\n", dir.display());
    let rows = crate::create::scan(store, &dir, None);
    if rows.is_empty() {
        println!("没扫到候选项目名。把情况交给用户，问一个名字，再只跑这一条：");
        println!("  tba create --name \"<用户给的名字>\" --go");
        println!("（--go = 建项目 + 写 MCP 配置；tba 不再自动领任务）");
        return Ok(());
    }
    println!("候选项目名（把这份原样交给用户拍板，不要自己挑）：");
    print_name_rows(&rows);

    // 人自己在终端敲：就地选号，一次做完，不用再记第二条命令。
    if std::io::stdin().is_terminal() {
        let picked = pick_name_interactive(&rows)?;
        println!("\n已选项目名: {picked}");
        return finish_bootstrap(store, &dir, &picked, None);
    }

    // agent 场景：不能替用户拍板，给一条收尾命令把剩下的全做完。
    println!("\n用户选定后只跑这一条，剩下的全部做完：");
    println!("  tba create --name \"<选定的名字>\" --go");
    println!("--go = 建/复用项目 + 补 7 状态 + 写绑定 + 写 MCP 配置；tba 不再自动领任务。");
    println!("MCP 只对下一次会话生效；本次会话照样能用命令行干活。");
    Ok(())
}

/// 找 DSH 投影缓存目录：DSH_PROFILE_DIR 可能是 <root>/profiles/<name>，向上找含 storages/session_projcache 的祖先。
fn agent_map_cache_dir() -> std::path::PathBuf {
    let profile = std::env::var("DSH_PROFILE_DIR").unwrap_or_else(|_| {
        std::path::PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default())
            .join(".dsh")
            .to_string_lossy()
            .to_string()
    });
    let mut dir = std::path::PathBuf::from(profile);
    loop {
        let candidate = dir.join("storages").join("session_projcache").join("sessions");
        if candidate.is_dir() { return candidate; }
        if !dir.pop() { break; }
    }
    std::path::PathBuf::from(std::env::var("USERPROFILE").unwrap_or_default())
        .join(".dsh/storages/session_projcache/sessions")
}

/// 模型价格指标短 key -> N（cache 命中价格 / 未命中输入价格，同币种相消）。
/// 输出不含模型名/数字；无效 key fallback hy4flash（N=40）。
const ADVICE_MODEL_N: &[(&str, u64)] = &[
    ("hy4flash", 40), ("dsflash", 20), ("gpt-sol", 50), ("gpt-astra", 100),
    ("gpt-luna", 100), ("claude-sonnet", 50), ("claude-opus", 50), ("claude-haiku", 100),
];
fn resolve_advice_n(cfg: &crate::config::Config) -> u64 {
    let key = cfg.advice_model.trim();
    ADVICE_MODEL_N.iter().find(|(k, _)| *k == key).map(|(_, n)| *n).unwrap_or(40)
}

/// 从 DSH 投影缓存取下一轮提示词压力；raw state 没 projectedTokens 时按 token-meter wire 自算。
fn projected_tokens(v: &serde_json::Value) -> Option<u64> {
    let cp = v.pointer("/record/rows/contextPressure/val")?;
    if let Some(p) = cp.get("projectedTokens").and_then(|x| x.as_u64()) { return Some(p) }
    let pressure = cp.get("pressureTokens")?.as_u64()?;
    let surface = cp.get("surfaceTokens").and_then(|x| x.as_u64()).unwrap_or(0);
    let projected = match cp.get("sampledSurfaceTokens").and_then(|x| x.as_u64()) {
        Some(sampled) => pressure.saturating_add(surface).saturating_sub(sampled),
        None => pressure,
    };
    Some(projected)
}

/// 用 projectedTokens 乘最近一次请求的缓存/未命中价格权重，得到 resume 等效成本。
fn advice_eqn(v: &serde_json::Value, n: u64) -> Option<u128> {
    let projected = projected_tokens(v)?;
    if projected == 0 { return None }
    let b = v.pointer("/record/rows/tokenUsage/val/last/buckets")?;
    let cached = b.get("cacheReadTokens").and_then(|x| x.as_u64()).unwrap_or(0) as u128;
    let uncached = (b.get("uncachedInputTokens").and_then(|x| x.as_u64()).unwrap_or(0) as u128)
        .saturating_add(b.get("cacheWriteTokens").and_then(|x| x.as_u64()).unwrap_or(0) as u128);
    let total = cached.saturating_add(uncached);
    if total == 0 { return None }
    let weighted = cached.saturating_mul(n as u128).saturating_add(uncached.saturating_mul(1000));
    Some((projected as u128).saturating_mul(weighted) / total)
}

/// agent-map 只输出两种建议：can use / do not reuse。
/// 旧四档折叠：resume → can use；cautious/rebuild → do not reuse；无数据（旧 unknown）也按 do not reuse。
/// 判定仍看下一轮上下文压力的等效成本；compact 后 projectedTokens 下降立即生效，数字只参与判定不打印。
fn agent_map_advice(projection_dir: &std::path::Path, child_id: &str, n: u64) -> &'static str {
    let p = projection_dir.join(format!("{child_id}.json"));
    let text = match std::fs::read_to_string(&p) { Ok(s) => s, Err(_) => return "do not reuse" };
    let v: serde_json::Value = match serde_json::from_str(&text) { Ok(v) => v, Err(_) => return "do not reuse" };
    let Some(eqn) = advice_eqn(&v, n) else { return "do not reuse" };
    // 旧 10k 以下为 resume；其余成本档位和读不到数据都保守判为不可复用。
    if eqn < 10_000_000 { "can use" } else { "do not reuse" }
}

/// 主会话等效成本 >=20k（配置 N）时提醒 lead 新开会话；读不到不提醒。
fn lead_session_needs_new_session(v: &serde_json::Value, n: u64) -> bool {
    advice_eqn(v, n).map_or(false, |eqn| eqn >= 20_000_000)
}

/// 裸 sub 自动 clear：只看当前会话最近一次的未缓存输入 token，> 30k 才清。
const AUTO_CLEAR_UNCACHED_INPUT_THRESHOLD: u64 = 30_000;
fn current_session_needs_auto_clear(buckets: Option<&serde_json::Value>) -> bool {
    let Some(b) = buckets else { return false };
    b.get("uncachedInputTokens")
        .and_then(|x| x.as_u64())
        .map_or(false, |n| n > AUTO_CLEAR_UNCACHED_INPUT_THRESHOLD)
}

/// `tba agent-map`：派子代理前看本会话已有 aN 与建议。
/// 数据源：DSH 投影缓存（不自己记账）。只输出任务名与建议，绝不打印 token 数字。
fn agent_map(store: &Store) -> Result<(), String> {
    let sid = std::env::var("DSH_SESSION_ID").unwrap_or_default();
    let sid = sid.trim();
    if sid.is_empty() {
        return Err("DSH_SESSION_ID 未设置：agent-map 要读当前 DSH 会话投影，请在 DSH 会话里跑。".to_string());
    }
    let dir = agent_map_cache_dir();
    if !dir.is_dir() {
        return Err(format!("找不到 DSH 投影缓存目录: {}", dir.display()));
    }
    let file = session_projection_file(&dir, sid).ok_or_else(|| {
        format!("找不到当前会话投影（sid={sid}），缓存目录: {}", dir.display())
    })?;
    let text = std::fs::read_to_string(file).map_err(|e| format!("读会话投影失败: {e}"))?;
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("解析会话投影失败: {e}"))?;
    // magpie 账号切换：读投影模型 + 本机网关用量；失败一律降级到原 advice。
    let account_switched = crate::magpie_switch::enabled()
        && crate::magpie_switch::current_account(&v)
            .map_or(false, |acct| crate::magpie_switch::switched(&store.root, &acct));
    let entries = v.pointer("/record/rows/subagentCatalog/val/head/values").and_then(|x| x.as_array());
    println!("Session agents ({sid}):");
    match entries {
        Some(entries) if !entries.is_empty() => {
            for e in entries {
                let name = e.get("name").and_then(|x| x.as_str()).unwrap_or("agent-?");
                // 只显示 aN 执行任务；聊天专用 subagent/其它非 aN 不进派活图。
                if !is_agent_tag(name) { continue }
                let label = e.get("label").and_then(|x| x.as_str()).unwrap_or("(no label)");
                let child = e.get("childId").and_then(|x| x.as_str()).unwrap_or("");
                let advice = if account_switched {
                    // 换号属于旧 rebuild：明确不可复用。
                    "do not reuse"
                } else if child.is_empty() {
                    // 没有 childId 属于旧 unknown：保守判为不可复用。
                    "do not reuse"
                } else {
                    agent_map_advice(&dir, child, resolve_advice_n(&store.load_config()))
                };
                // advice 只有 can use / do not reuse 两种；[换号] 只是原因标记，不是第三种建议。
                let marker = if account_switched { "  [换号]" } else { "" };
                println!("{name}  {label}  advice: {advice}{marker}");
            }
        }
        Some(_) => println!("(no agents yet)"),
        None => println!("subagent:0,u can start at a1"),
    }
    // 主会话成本偏高时追加一行提醒（不影响 advice 集合，读不到就静默）。
    if lead_session_needs_new_session(&v, resolve_advice_n(&store.load_config())) {
        println!("Lead session: new session advised");
    }
    Ok(())
}
/// 查当前 sid 的 bridge 进程 PID（脚本 Test-ExeMarker 用同一 needle）。有就返回 PID。
fn find_dsh_bridge_pid(sid: &str) -> Option<u32> {
    let needle = format!("mortis-session-bridge.mjs --session-id {sid}");
    let ps = format!(
        "Get-CimInstance Win32_Process -Filter \"Name='node.exe'\" | Where-Object {{ $_.CommandLine -and $_.CommandLine.Contains('{needle}') }} | Select-Object -First 1 -ExpandProperty ProcessId"
    );
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-Command", &ps]);
    crate::proc::hide(&mut cmd);
    let out = cmd.output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    s.lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())?
        .parse::<u32>()
        .ok()
}

/// koishi-mortis 仓库根目录。优先级：TBA_MORTIS_REPO > config.toml mortis_repo > 报错。
fn resolve_mortis_repo(store: &Store) -> Result<String, String> {
    if let Ok(v) = std::env::var("TBA_MORTIS_REPO") {
        let v = v.trim().to_string();
        if !v.is_empty() {
            return Ok(v);
        }
    }
    let cfg = store.load_config();
    let v = cfg.mortis_repo.trim().to_string();
    if !v.is_empty() {
        return Ok(v);
    }
    Err(
        "未配置 mortis 仓库路径。用 `tba config --mortis-repo <仓库目录>` 持久配置，\
         或临时设环境变量 TBA_MORTIS_REPO=<仓库目录>（优先级更高）。".to_string(),
    )
}

/// node.exe 路径。优先级：TBA_MORTIS_NODE > config mortis_node > Program Files > PATH > 报错。
fn resolve_mortis_node(store: &Store) -> Result<String, String> {
    if let Ok(v) = std::env::var("TBA_MORTIS_NODE") {
        let v = v.trim().to_string();
        if !v.is_empty() {
            return Ok(v);
        }
    }
    let cfg = store.load_config();
    let v = cfg.mortis_node.trim().to_string();
    if !v.is_empty() {
        return Ok(v);
    }
    let pf = r"C:\Program Files\nodejs\node.exe";
    if std::path::Path::new(pf).is_file() {
        return Ok(pf.to_string());
    }
    // PATH 兜底：逐个目录找 node.exe。
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(';') {
            let candidate = std::path::Path::new(dir.trim()).join("node.exe");
            if candidate.is_file() {
                return Ok(candidate.to_string_lossy().to_string());
            }
        }
    }
    Err("找不到 node.exe。用 `tba config --mortis-node <node.exe 路径>` 或 TBA_MORTIS_NODE 指定。".to_string())
}

/// 查已有的 `tba sub` 进程（命令行含空格 sub，排除 serve / mortis）。有就返回 PID。
fn find_tba_sub_pid() -> Option<u32> {
    let ps = "Get-CimInstance Win32_Process -Filter \"Name='tba.exe'\" | Where-Object { $_.CommandLine -and $_.CommandLine.Contains(' sub') -and -not $_.CommandLine.Contains(' serve') -and -not $_.CommandLine.Contains(' mortis') } | Select-Object -First 1 -ExpandProperty ProcessId";
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-Command", ps]);
    crate::proc::hide(&mut cmd);
    let out = cmd.output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    s.lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())?
        .parse::<u32>()
        .ok()
}


// 抢占同工作区的旧 sub：从独立 PID 文件读出 PID，确认是 tba.exe sub 后杀掉。
// PID 不能写进 .lock（LockFileEx 独占，别的句柄连读都被拒），故单独放 .pid。
// 不同工作区 key 不同，不会误杀别的项目。
fn kill_old_sub_by_pid(pid_path: &std::path::Path) -> bool {
    let Ok(s) = std::fs::read_to_string(pid_path) else { return false };
    let Ok(pid) = s.trim().parse::<u32>() else { return false };
    if pid == 0 || pid == std::process::id() { return false; }
    // 确认活着且确实是 tba.exe sub，避免 PID 复用误杀别的进程。
    let ps = format!(
        "$p = Get-CimInstance Win32_Process -Filter \"ProcessId={pid}\"; if ($p -and $p.Name -eq 'tba.exe' -and $p.CommandLine -match '\\bsub\\b' -and $p.CommandLine -notmatch ' serve' -and $p.CommandLine -notmatch ' mortis') {{ 'yes' }}"
    );
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-Command", &ps]);
    crate::proc::hide(&mut cmd);
    let out = match cmd.output() { Ok(o) => o, Err(_) => return false };
    if String::from_utf8_lossy(&out.stdout).trim() != "yes" { return false; }
    let kill = format!("Stop-Process -Id {pid} -Force -ErrorAction SilentlyContinue");
    let mut k = std::process::Command::new("powershell.exe");
    k.args(["-NoProfile", "-Command", &kill]);
    crate::proc::hide(&mut k);
    let _ = k.output();
    true
}
pub fn run() -> Result<(), String> {
    let store = Store::new();
    store.ensure_dirs()?;
    let cli = crate::Cli::parse_from(normalize_args(std::env::args_os().collect()));

    // --path <path>：先切到指定工作区，后续 .tba/project 绑定、脚本/日志都按该目录解析。
    let cli_path = match &cli.cmd {
        Some(Cmd::Subagent { path, .. }) | Some(Cmd::Task { path, .. }) => path.as_deref(),
        _ => None,
    };
    if let Some(p) = cli_path {
        if !p.trim().is_empty() {
            std::env::set_current_dir(p)
                .map_err(|e| format!("--path 切换工作目录失败({p})：{e}"))?;
        }
    }

    // 任何命令启动都顺带给「本会话占着的 running 任务」刷一次心跳：
    // 会话还活着（还在跑 tb）就不该被当成僵尸回收，长构建期间尤其需要。
    // sweep / hello 除外——sweep 是来回收的，先续命就回收不掉了。
    // onboard 也除外：第一次会话只做设备接入，不该碰任务队列的任何状态。
    if !matches!(
        &cli.cmd,
        Some(Cmd::Sweep { .. }) | Some(Cmd::Hello { .. }) | Some(Cmd::Onboard)
    ) {
        store.beat_agent(&current_agent());
    }
    // 不带子命令 = 零参数自举。陌生 agent 只要会敲 `tba` 这一个词就能开工：
    //   - 当前目录有 .tba/project -> 直接当 go 领任务
    //   - 没有 -> 列候选交用户拍板；交互终端就地选号后一次做完，
    //            agent（非终端）拿到一条 `tba create --name X --go` 收尾
    // 双击窗口由 tbagui.exe 承担，tba.exe 无参数不再开 GUI。
    let cmd = match cli.cmd {
        Some(c) => c,
        None => {
            if crate::ops::read_project_binding().is_some() {
                Cmd::Subagent {
                    target: None,
                    project: None,
                    name: None,
                    agent_tag: None,
                    mortis_ws: true,
                    no_mortis_ws: false,
                    lead: None,
                    path: None,
                    task: Vec::new(),
                }
            } else {
                return auto_bootstrap(&store);
            }
        }
    };

    // GitButler 优先于 Teambition：每次启动先过这一关。
    // agent 靠 GitButler CLI 管分支/提交，缺它后面全白跑；git 是它的系统级依赖。
    // 例外：
    //   - gitbutler 子命令本身（就是用来装/查它的）
    //   - config/login/logout（引导前置）
    //   - ui（**关键**：窗口本身就是「显示状态 + 一键安装」的入口，
    //     拦掉它用户就没地方点安装了。窗口里会用状态卡自己检测）
    // TBA_SKIP_GITBUTLER=1 可强制跳过（排查问题用）。
    let gb_exempt = matches!(
        &cmd,
        Cmd::GitButler { .. }
            | Cmd::Config { .. }
            | Cmd::Login { .. }
            | Cmd::Logout { .. }
            // 自检是「装东西之前」就要能跑的命令：没装 but 也得能查
            // 为什么编不了，否则用户卡在一个查不了的状态里。
            // - git 通用能力（status / main / create / tag）只依赖系统 git，不依赖
            //   GitButler CLI。is_gb_project 在 but 不存在时自然返回 false 走普通 git 分支；
            //   拦住它等于「没装 GitButler 就建不了 GitHub 仓库」，纯属误伤。
            // - 项目接入链路（create / ensure-project / prompt --init）只连 Teambition，
            //   不需要 but.exe。没装 GitButler 的设备正是最需要接入的设备，拦住等于死锁。
            | Cmd::Doctor
            | Cmd::AgentMap
            | Cmd::Git { .. }
            | Cmd::Create { .. }
            | Cmd::Refresh { .. }
            | Cmd::EnsureProject { .. }
            | Cmd::Prompt { init: true, .. }
            | Cmd::SessionSet { .. }
            // MCP server / 配置打印：挂给陌生 agent 用的入口，缺 but 也必须能起。
            | Cmd::Serve
            | Cmd::Mcp { .. }
            // 设备接入是「什么都没装」时跑的第一条命令，缺 but.exe 更不能被拦。
            | Cmd::Onboard
            | Cmd::Ui
            | Cmd::Mortis
    );
    if !gb_exempt && std::env::var("TBA_SKIP_GITBUTLER").is_err() {
        let gb = crate::gitbutler::detect(&store);
        let git_ver = crate::gitbutler::git_available();
        if !gb.found || git_ver.is_none() {
            crate::gitbutler::print_missing_guidance(&gb, &git_ver);
            let mut missing = Vec::new();
            if !gb.found {
                missing.push("GitButler CLI");
            }
            if git_ver.is_none() {
                missing.push("git");
            }
            return Err(format!("缺少 {}（优先级高于 Teambition，先装上）", missing.join(" 和 ")));
        }
    }

    match cmd {
        Cmd::SessionSet { action, cwd, session_id } => {
            if action != "set" {
                return Err(format!("未知 session 动作 {action:?}。可选：set"));
            }
            let n = crate::mortis_binding::set_named_session_for_cwd(&cwd, &session_id)?;
            println!("lead{n}：已更新 session={}", session_id.trim());
        }
        Cmd::LeadMirror { session_id, file } => {
            let text = std::fs::read_to_string(&file)
                .map_err(|e| format!("读 {file} 失败: {e}"))?;
            let _ = crate::ops::lead_mirror(&store, &session_id, &text);
        }
        Cmd::LeadUsage { session_id, content, usage } => {
            let _ = crate::ops::lead_usage(&store, &session_id, &content, &usage);
        }
        Cmd::GitButler { action, path } => match action.as_str() {
            "set" => {
                let p = path.ok_or("要指定 --path <but.exe 路径，或它所在目录>")?;
                println!("{}", crate::gitbutler::set_path(&store, &p)?);
            }
            "clear" => println!("{}", crate::gitbutler::clear_path(&store)?),
            "status" => {
                let gb = crate::gitbutler::detect(&store);
                if gb.found {
                    let ver = gb.version.clone().unwrap_or_else(|| "版本未知".to_string());
                    println!(
                        "✓ GitButler CLI {ver} · 来源: {} · {}",
                        gb.source.map(|s| s.label()).unwrap_or("?"),
                        gb.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()
                    );
                    match gb.project_setup {
                        Some(true) => println!("  当前目录已是 GitButler 项目"),
                        Some(false) => println!("  当前目录还没配置（跑 but setup 把它纳入 GitButler）"),
                        None => {}
                    }
                } else {
                    let git_ver = crate::gitbutler::git_available();
                    crate::gitbutler::print_missing_guidance(&gb, &git_ver);
                    return Err("未检测到 GitButler CLI".to_string());
                }
                match crate::gitbutler::git_available() {
                    Some(v) => println!("✓ git {v}"),
                    None => {
                        println!("✗ 未检测到 git: {}", crate::gitbutler::GIT_DOWNLOAD_URL);
                        return Err("未检测到 git".to_string());
                    }
                }
            }
            "install" => {
                crate::gitbutler::install(&store)?;
            }
            "path" => {
                let gb = crate::gitbutler::detect(&store);
                match gb.path {
                    Some(p) => println!("{}", p.display()),
                    None => return Err("未检测到 GitButler CLI".to_string()),
                }
            }
            other => {
                return Err(format!("未知动作: {other}（status / install / path）"));
            }
        },
        Cmd::Login { token } => {
            crate::oauth::login(&store, token)?;
        }
        Cmd::Logout => {
            crate::oauth::logout(&store)?;
        }
        Cmd::Config { show, url, tool, mortis_script, mortis_repo, mortis_node, advice_model } => {
            let mut cfg = store.load_config();
            let switched = url.is_some() || tool.is_some() || mortis_script.is_some()
                || mortis_repo.is_some() || mortis_node.is_some() || advice_model.is_some();
            if let Some(t) = tool {
                let t = t.trim().to_string();
                cfg.tool_path = t.clone();
                store.save_config(&cfg)?;
                if t.is_empty() {
                    println!("tool_path 已清空，文案改回用当前 exe 的真实路径。");
                } else {
                    println!("tool_path 已设为: {t}（文案里的命令都会写这个路径）");
                }
            }
            if let Some(s) = mortis_script {
                let s = s.trim().to_string();
                cfg.mortis_script = s.clone();
                store.save_config(&cfg)?;
                if s.is_empty() {
                    println!("mortis_script 已清空。");
                } else {
                    println!("mortis_script 已设为: {s}（legacy，tba mortis 已不再使用）");
                }
            }
            if let Some(s) = mortis_repo {
                let s = s.trim().to_string();
                cfg.mortis_repo = s.clone();
                store.save_config(&cfg)?;
                if s.is_empty() {
                    println!("mortis_repo 已清空。");
                } else {
                    println!("mortis_repo 已设为: {s}");
                }
            }
            if let Some(s) = mortis_node {
                let s = s.trim().to_string();
                cfg.mortis_node = s.clone();
                store.save_config(&cfg)?;
                if s.is_empty() {
                    println!("mortis_node 已清空（恢复自动探测）。");
                } else {
                    println!("mortis_node 已设为: {s}");
                }
            }
            if let Some(s) = advice_model {
                let s = s.trim().to_string();
                cfg.advice_model = if s.is_empty() { "hy4flash".to_string() } else { s.clone() };
                store.save_config(&cfg)?;
                if s.is_empty() {
                    println!("advice_model 已恢复默认: hy4flash");
                } else {
                    println!("advice_model 已设为: {}", cfg.advice_model);
                }
            }
            if let Some(u) = url {
                let u = u.trim().to_string();
                if u.is_empty() {
                    return Err("url 为空".to_string());
                }
                cfg.mcp_url = u;
                store.save_config(&cfg)?;
                println!("mcp_url 已切换为: {}", cfg.mcp_url);
                println!(
                    "token {}。",
                    if cfg.token().is_some() {
                        "未动，已保留"
                    } else {
                        "不存在（未登录）"
                    }
                );
            }
            if show || !switched {
                println!("mcp_url:      {}", cfg.mcp_url);
                match cfg.token() {
                    Some(t) => {
                        let masked = if t.chars().count() > 10 {
                            let head: String = t.chars().take(6).collect();
                            let tail: String = t.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
                            format!("{head}...{tail}")
                        } else {
                            "****".to_string()
                        };
                        println!("access_token: {masked} (已登录)");
                    }
                    None => println!("access_token: 未设置"),
                }
                if !cfg.tool_overrides.is_empty() {
                    println!("tool_overrides: {} 项", cfg.tool_overrides.len());
                }
                println!(
                    "tool_path:    {}",
                    if cfg.tool_path.is_empty() {
                        "(未设，用当前 exe 真实路径)"
                    } else {
                        &cfg.tool_path
                    }
                );
                println!(
                    "mortis_script: {} (legacy, unused)",
                    if cfg.mortis_script.is_empty() {
                        "(未设)"
                    } else {
                        &cfg.mortis_script
                    }
                );
                println!(
                    "mortis_repo:   {}",
                    if cfg.mortis_repo.is_empty() {
                        "(未设，用 TBA_MORTIS_REPO 环境变量指定)"
                    } else {
                        &cfg.mortis_repo
                    }
                );
                println!(
                    "mortis_node:   {}",
                    if cfg.mortis_node.is_empty() {
                        "(未设，自动探测)"
                    } else {
                        &cfg.mortis_node
                    }
                );
                println!(
                    "advice_model:  {}",
                    if cfg.advice_model.is_empty() { "hy4flash (默认)" } else { &cfg.advice_model }
                );
                println!("\n配置文件: {}", store.root.join("config.toml").display());
            }
        }
        Cmd::Projects => {
            let mut ctx = Ctx::new(store.clone(), false)?;
            let projects = ctx.list_projects()?;
            store.save_projects_cache(
                &projects
                    .iter()
                    .map(|p| (p.id.clone(), p.name.clone()))
                    .collect::<Vec<_>>(),
            )?;
            if projects.is_empty() {
                println!("没有项目。");
            }
            for p in &projects {
                println!("{}\t{}", p.id, p.name);
            }
        }
        Cmd::Refresh { f } => {
            let dir = std::env::current_dir().map_err(|e| format!("读当前目录失败: {e}"))?;
            match crate::ops::refresh_agents_at(&dir, "tba", f) {
                Some(p) => println!("已刷新 AGENTS.md: {}（{}）", p.display(), if f { "整份覆盖" } else { "只刷自动块" }),
                None => println!("AGENTS.md 无需改动"),
            }
        }
        Cmd::Init { project } => {
            // 列名统一用中文状态名：顺手把本地 config 的 tasklist_* 归一到默认值
            // （load-modify-save，token 不动）。老 config 若是数字列名，Config::load 已归一，这里落盘。
            let mut cfg = store.load_config();
            cfg.tasklist_queue = DEFAULT_TASKLIST_QUEUE.to_string();
            cfg.tasklist_claim = DEFAULT_TASKLIST_CLAIM.to_string();
            cfg.tasklist_wait = DEFAULT_TASKLIST_WAIT.to_string();
            cfg.tasklist_done = DEFAULT_TASKLIST_DONE.to_string();
            cfg.tasklist_closed = DEFAULT_TASKLIST_CLOSED.to_string();
            cfg.tasklist_memory = DEFAULT_TASKLIST_MEMORY.to_string();
            store.save_config(&cfg)?;

            let mut ctx = Ctx::new(store.clone(), false)?;
            let stages = ctx.ensure_stages(&project)?;
            // skill / mem 平时是懒建的（第一次用才建）。init 一次性补齐，
            // 让「7 个工作流状态」在建项目时就是齐的，看板上一眼看全。
            for aux in [SKILL_STATE, MEMORY_STATE] {
                let _ = ctx.ensure_state(&project, aux);
            }
            let stages = ctx.list_stages(&project).unwrap_or(stages);
            println!("项目 {project} 的工作流状态（7 个已自动补齐）:");
            for s in &stages {
                // skill / mem 是「用途状态」不是阶段，标出来免得看混。
                let tag = if s.name == MEMORY_STATE {
                    "  ← 用途状态：项目记忆"
                } else if s.name == SKILL_STATE {
                    "  ← 用途状态：skill"
                } else {
                    ""
                };
                println!("  {}\t{}{}", s.id, s.name, tag);
            }

            // 看板列：新版 MCP 有 task-list-create，复用同一个 ctx 自动补齐 6 个中文列（含记忆），
            // 不再让人去网页手动建。补不动（老服务端 / 没分组 / 接口拒）才降级成
            // 「项目链接 + 手动补列」引导。和 create / go 共用一份，说法不漂移。
            // 查询失败不算「一列都没有」，别拿一次接口失败误导人去重建 6 列。
            let r = ctx.ensure_tasklists(&project);
            print!("{}", crate::ops::tasklist_guidance(&project, &r, true));
        }
        Cmd::EnsureProject {
            name,
            project,
            dry_run,
            yes,
        } => {
            if dry_run {
                print_name_candidates(&store, name.as_deref(), project.as_deref());
                return Ok(());
            }
            // 没给名字也没给 id：先让用户看到候选再决定。
            // 以前这里直接用目录名建——目录名经常是 code / tmp / 工具名，
            // 一建就是错名字的项目，删起来还得去网页。真要目录名就显式 --yes。
            let no_name = name.as_deref().map(str::trim).unwrap_or("").is_empty();
            let no_id = project.as_deref().map(str::trim).unwrap_or("").is_empty();
            if no_name && no_id && !yes {
                print_name_candidates(&store, None, None);
                return Err("没给项目名，先别建：让用户从上面挑一个，再跑 \
                            `tba ensure-project --name \"<选定的名字>\"`。\
                            确实要用当前目录名就加 `--yes`。"
                    .to_string());
            }
            let mut ctx = Ctx::new(store.clone(), false)?;
            // 没给名字也没给 id 时用当前目录名——这条命令本来就是「给这个目录接项目」，
            // 显式调用即代表用户同意按目录名新建。
            let want = name
                .clone()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(cwd_name);
            let (p, created) = ctx.ensure_project(Some(want.as_str()), project.as_deref(), true)?;
            // 补齐 5 阶段 + skill/记忆两个用途状态 + 6 个中文看板列（含记忆列），都幂等。
            let stages = ctx.ensure_stages(&p.id)?;
            for aux in [SKILL_STATE, MEMORY_STATE] {
                let _ = ctx.ensure_state(&p.id, aux);
            }
            let mem = ctx.ensure_state(&p.id, MEMORY_STATE)?;
            let tasklists = ctx.ensure_tasklists(&p.id);
            // 记本地绑定：之后 tb prompt 不带 --project 也能认出本项目。
            let bound = write_project_binding(&p.id)?;
            // 刷新本地项目缓存：GUI 启动先用它秒开；点「刷新」还会重新拉。
            if let Ok(all) = ctx.list_projects() {
                let _ = store.save_projects_cache(
                    &all.iter()
                        .map(|x| (x.id.clone(), x.name.clone()))
                        .collect::<Vec<_>>(),
                );
            }
            println!(
                "项目就绪: {}\t{}{}",
                p.id,
                p.name,
                if created { "（新建）" } else { "（复用）" }
            );
            println!("工作流状态: {} 个已补齐", stages.len());
            println!("记忆状态: {} ({})", mem.name, mem.id);
            println!("本地绑定: {}", bound.display());
            print!("{}", crate::ops::tasklist_guidance(&p.id, &tasklists, true));
            println!("下一步: tb prompt --project {}", p.id);
        }
        Cmd::Create {
            name,
            dir,
            project,
            dry,
            go,
        } => {
            let target = match dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(d) => std::path::PathBuf::from(d),
                None => std::env::current_dir().map_err(|e| format!("拿不到当前目录: {e}"))?,
            };
            let target = std::fs::canonicalize(&target)
                .map_err(|e| format!("目录不存在或打不开 {}: {e}", target.display()))?;

            println!("扫描目录: {}", target.display());
            let rows = crate::create::scan(&store, &target, None);
            if rows.is_empty() {
                return Err(
                    "没找到可用的名字线索：没有 git remote，也没有 Cargo.toml / package.json 这类清单。\n\
                     直接问用户要一个项目名，再跑 `tba create --name \"<名字>\" --go`。"
                        .to_string(),
                );
            }
            println!("\n候选项目名（编号 + 名字 + 来源 + Teambition 同名情况）：");
            print_name_rows(&rows);

            if dry {
                println!("\n--dry：只列候选。没有创建项目，也没有写任何文件。");
                println!("拍板后跑：tba create --name \"<选定的名字>\" --dir \"{}\"", target.display());
                println!("要顺手写 MCP 配置，加 --go。");
                return Ok(());
            }

            // 给了 --name 就是用户已拍板，直接用；否则在终端里停下等选号。
            let picked = match name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(n) => n.to_string(),
                None => pick_name_interactive(&rows)?,
            };
            println!("\n已选项目名: {picked}");
            if go {
                // 自举一条龙：建项目 + 写 MCP。tba 不再自动领任务。
                // 留在 Create 分支内部调用，天然走 Create 的 GitButler 豁免。
                return finish_bootstrap(&store, &target, &picked, project.as_deref());
            }
            let r = crate::create::create(&store, &target, &picked, project.as_deref())?;
            print!("{}", r.report());
        }
        Cmd::Skills { project } => {
            let skills = list_skills(&store, &project)?;
            let switches = store.load_switches();
            let sw = switches.get(&project).cloned().unwrap_or_default();
            if skills.is_empty() {
                println!("没有 skill。用 tb skill-push 添加。");
            }
            for k in &skills {
                let on = sw.get(&k.name).cloned().unwrap_or(false);
                println!(
                    "[{}] {}\t{}",
                    if on { "开" } else { "关" },
                    k.name,
                    k.task_id
                );
            }
        }
        Cmd::Skill { name, project } => {
            // 按需读取：agent 文案里只列 skill 名字，用到哪个才来读哪个，
            // 不再把全部 skill 全文塞进文案（那是文案 token 的最大头）。
            let skills = list_skills(&store, &project)?;
            let k = skills
                .iter()
                .find(|k| k.name == name)
                .ok_or_else(|| {
                    format!(
                        "没有名为「{name}」的 skill。用 tb skills --project {project} 看有哪些"
                    )
                })?;
            println!("{}", k.content);
        }
        Cmd::SkillPush { project, file, name } => {
            let content = std::fs::read_to_string(&file).map_err(|e| format!("读文件失败: {e}"))?;
            let name = name.unwrap_or_else(|| {
                std::path::Path::new(&file)
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "skill".to_string())
            });
            println!("{}", push_skill(&store, &project, &name, &content)?);
        }
        Cmd::SkillInit { project, name } => {
            println!(
                "{}",
                crate::ops::init_builtin_skills(&store, &project, name.as_deref())?
            );
        }
        Cmd::SkillRm { project, name } => {
            println!("{}", crate::ops::archive_skill(&store, &project, &name)?);
        }
        Cmd::Cap {
            action,
            name,
            summary,
            body,
            off,
            always,
            no_always,
        } => {
            println!(
                "{}",
                cap_cmd(
                    &store,
                    action.as_deref().unwrap_or("list"),
                    name.as_deref(),
                    summary.as_deref(),
                    body.as_deref(),
                    off,
                    if always {
                        Some(true)
                    } else if no_always {
                        Some(false)
                    } else {
                        None
                    }
                )?
            );
        }
        Cmd::SkillTpl => {
            // 内置模板已经搬进本地能力库：那是跨项目的，agent 平时该用 tba cap。
            // 这里只做「还认得老命令」的指路，不再列第二份目录，免得两处说法打架。
            println!("内置模板已移到本地能力库（跨项目共享，窗口里能改）：");
            println!("  tba cap list     看有哪些");
            println!("  tba cap <名字>   读正文");
            println!("可选名字: shot / git-main / release / gui-notes");
            println!("确实要把某条钉到云端某个项目时才用: tba skill-init --project <id> --name <名>");
        }
        Cmd::SkillMem { project, open } => {
            // 项目名只用来写文件标题，取不到就用 id，不阻断导出。
            let mut ctx = Ctx::new(store.clone(), false)?;
            let pname = ctx
                .list_projects()
                .unwrap_or_default()
                .into_iter()
                .find(|p| p.id == project)
                .map(|p| p.name)
                .unwrap_or_else(|| project.clone());
            drop(ctx);
            let r = export_skill_mem(&store, &project, &pname)?;
            println!(
                "已导出：skill {} 个（启用 {}）、记忆 {} 条 {} 字",
                r.skill_count, r.skill_on, r.mem_count, r.mem_chars
            );
            println!("目录: {}", r.dir.display());
            println!("  {}", r.skill_file.display());
            println!("  {}", r.mem_file.display());
            if open {
                open_folder(&r.dir)?;
                println!("已打开文件夹。");
            }
        }
        Cmd::Switch { project, skill, on, off } => {
            if !on && !off {
                return Err("必须指定 --on 或 --off".to_string());
            }
            store.set_switch(&project, &skill, on)?;
            println!("skill「{skill}」已{}。", if on { "开启" } else { "关闭" });
        }
        Cmd::Tasks { project, stage } => {
            let mut ctx = Ctx::new(store.clone(), false)?;
            let stages = ctx.ensure_stages(&project)?;
            let names: Vec<String> = match &stage {
                Some(s) => vec![s.clone()],
                None => ALL_STAGES.iter().map(|s| s.to_string()).collect(),
            };
            for n in names {
                let st = ctx
                    .find_stage(&stages, &n)
                    .ok_or_else(|| format!("缺少「{n}」阶段"))?;
                let tasks = ctx.list_tasks(&project, st)?;
                println!("== {} ({}) ==", n, tasks.len());
                for t in &tasks {
                    println!("  {}\t{}\t{}", t.id, t.created, t.title);
                }
            }
        }
        Cmd::Show { target } => {
            let task_id = parse_task_ref(&target);
            if task_id.is_empty() {
                return Err("没解析出任务 id。用法: tb show https://www.teambition.com/task/<id>".into());
            }
            let mut ctx = Ctx::new(store.clone(), false)?;
            let project_id = ctx.task_project_id(&task_id)?;
            let stages = ctx.ensure_stages(&project_id)?;
            let t = ctx.task_info(&task_id)?;
            let stage_name = stages
                .iter()
                .find(|s| s.id == t.stage_id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "(未知)".to_string());
            let list_name = ctx.task_list_name(&project_id, &task_id);
            let done = stage_name == STAGE_DONE || stage_name == STAGE_CLOSED;
            println!("task_id:   {}", t.id);
            println!("task_name: {}", t.title);
            println!("project:   {project_id}");
            println!("状态:      {stage_name}");
            println!("看板列:    {}", if list_name.is_empty() { "(未知)" } else { &list_name });
            println!("是否完成:  {}", if done { "是" } else { "否" });
            if let Some(c) = store.find_active_claim(&task_id) {
                println!(
                    "本地台账:  {} / {} / 心跳 {}",
                    c.task_id,
                    c.stage_to,
                    c.heartbeat()
                );
            }
        }
        Cmd::Go { .. } => {
            eprintln!("tba go 已废弃：改用 `tba sub`（裸监听）；派活走 `tba_dispatch({{tag,title,brief}})`。");
            return Ok(());
        }
        Cmd::Subagent { target, project, name, agent_tag, mut mortis_ws, no_mortis_ws, lead, task, .. } => {
            use std::io::Write;
            // 只有显式 `tba sub mortis` 才连 mortis WS；--lead N 的完整绑定在 lead 任务就绪后写。
            let is_mortis_target = matches!(target.as_deref(), Some(t) if t.trim().eq_ignore_ascii_case("mortis"));
            if is_mortis_target {
                mortis_ws = true;
            }
            let target = if is_mortis_target { None } else { target };
            // 跟了文字：新建一条任务并开工，不再派子代理。
            // 标题即文字，置「进行中」+ 看板列「进行中」。
            // 给了 --agent-tag 时，标题直接写 `aN:` 前缀（建任务模式以前会忽略这个
            // 参数，用户踩过坑），并把 tag 记进 claim.note 供收尾识别。
            if !task.is_empty() {
                let desc = task.join(" ");
                let desc = agent_tag
                    .as_deref()
                    .map(|tag| agent_tagged_title(tag, desc.trim()))
                    .unwrap_or_else(|| desc.trim().to_string());
                let pid = resolve_project(project.as_deref(), name.as_deref())?;
                let r = start(&store, &pid, &desc, "", &current_agent())?;
                let (final_claim, reused) = if let Some(tag) = agent_tag.as_deref() {
                    if !tag.trim().is_empty() {
                        apply_agent_tag_reuse(&store, &r.claim, tag)?
                    } else {
                        (r.claim.clone(), false)
                    }
                } else {
                    (r.claim.clone(), false)
                };
                for w in &r.warnings {
                    eprintln!("警告: {w}");
                }
                println!(
                    "action: {}",
                    if reused {
                        "reused (已有活动任务)".to_string()
                    } else {
                        "created".to_string()
                    }
                );
                println!("已新建任务并开工：");
                println!("task_id:   {}", final_claim.task_id);
                println!("task_name: {}", final_claim.task_name);
                println!("project:   {}", final_claim.project_id);
                println!("链接:      {}", crate::ops::task_url(&final_claim.task_id));
                println!("状态:      未完成 -> 进行中（看板列「进行中」）");
                if r.existed {
                    println!("（同名任务已开工，复用原 claim）");
                }
                eprintln!("（建任务模式：没派子代理、没挂监听。要派子代理给已有任务就 `tba sub <task_id/链接>`；裸 `tba sub` 只做队列维护。）");
                let _ = std::io::stdout().flush();
                return Ok(());
            }
            // 派活分支已删除：`tba sub <id> --tag aN` 和 `tba sub <id>` 单条派活都退役。
            // 简报由 tba_dispatch 的 /tba/task-sub 落到本地 briefs/<task_id>.md，完整链路复用 task_new + post_dispatch_request。
            if agent_tag.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_some() {
                return Err(
                    "`tba sub <id> --tag aN` 派活分支已删除。改用 `tba_dispatch({tag,title,brief})`，bridge 自动激活 subagent。".to_string(),
                );
            }
            // target 给了：旧的按 task_id 单条派活路径已退役，只校验参数后给指引。
            // 没给：裸命令常驻监听，只做队列维护。
            if let Some(t) = &target {
                let tid = parse_task_ref(t.trim());
                if tid.is_empty() {
                    return Err("要给 task_id 或任务链接：tba sub <task_id>".into());
                }
                return Err(format!(
                    "`tba sub <task_id>` 单条派活已退役（任务 {tid}）。派活走 `tba_dispatch({{tag,title,brief}})`，bridge 自动激活 subagent。"
                ));
            }
            {
                // 裸 `tba sub`：常驻监听「未完成」列。空队列、领到任务后都不退出。
                // 简报已在建任务时写到本地 briefs/<task_id>.md，由 bridge 读出注入；不走下面单次派发的打印。
                // 没绑定项目（也没指定）时先走引导/接入：有名字就建好项目再监听，
                // 没名字就列候选交用户拍板。绝不自己起名、不盲目长挂空等。
                // 只做只读探测，sub 只做队列维护，不自动领任务。
                if project.as_deref().map(str::trim).unwrap_or("").is_empty()
                    && read_project_binding().is_none()
                {
                    match need_project_bootstrap(&store, None, name.as_deref())? {
                        Some((pid, _)) => {
                            // 建好项目后进入常驻监听；MCP 配置也已写好，不必再装一遍。
                            return subagent_watch(&store, &pid, mortis_ws && !no_mortis_ws, lead);
                        }
                        None => return Ok(()),
                    }
                }
                let pid = resolve_project(project.as_deref(), name.as_deref())?;
                subagent_watch(&store, &pid, mortis_ws && !no_mortis_ws, lead)?;
                return Ok(());
            }
        }
        Cmd::Task { action, project, tag, title, text, target, .. } => match action.as_str() {
            "new" | "sub" => {
                // 新子代理省略 --tag 时按当前 session 从 a1 重新计数（别的会话号段不占用）；
                // 显式 --tag aN 保留给「继续同一个子代理」，沿用已绑定的 task_id。
                let tag_given = tag.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                // 无 tag 时锁住分配+建任务，防止两个派活并发拿到同一个 aN。
                let _tag_lock = if tag_given.is_none() { Some(acquire_tag_map_lock(&store)?) } else { None };
                let (tag, fresh) = match tag_given {
                    Some(t) => (t, false),
                    None => (next_agent_tag(&store)?, true),
                };
                let tag = tag.as_str();
                let body = text.as_deref().unwrap_or("").trim();
                // --title 可省：从简报首行取一个短标题，lead 只给 tag + 简报即可派活。
                let title = title.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        let first = body.lines().next().unwrap_or("").trim()
                            .trim_start_matches(|c: char| c == '#' || c.is_whitespace()).trim();
                        let mut s: String = first.chars().take(48).collect();
                        if first.chars().count() > 48 { s.push('…'); }
                        if s.is_empty() { tag.to_string() } else { s }
                    });
                let project = resolve_project(project.as_deref(), None)?;
                let r = if fresh {
                    task_new_fresh(&store, &project, &title, body, tag)?
                } else {
                    task_new(&store, &project, &title, body, tag)?
                };
                // 原子派活：任务 + brief 落盘后请 bridge 直接 startActivation。
                // DISPATCH 仍打 stdout 做日志回执；派活失败只告警，不回滚已建任务。
                let dispatch_tag = r.tag.as_str();
                match post_dispatch_request(&store.root, dispatch_tag, &r.task_id, &r.title) {
                    Ok(_) => eprintln!("bridge 已自动激活 subagent {dispatch_tag}（task_id {}）", r.task_id),
                    Err(e) => eprintln!("⚠ bridge 自动派活失败（{e}）：任务已建，DISPATCH 行可作手动补派回执"),
                }
                println!("DISPATCH {} {}", dispatch_tag, r.task_id);
                let _ = std::io::stdout().flush();
            }
            "list" => {
                let project = resolve_project(project.as_deref(), None)?;
                let tasks = list_unfinished_tasks(&store, &project)?;
                if tasks.is_empty() {
                    println!("(没有未完成任务)");
                } else {
                    for t in tasks {
                        let note = if t.note.trim().is_empty() {
                            String::new()
                        } else {
                            format!("\t{}", t.note.lines().next().unwrap_or(""))
                        };
                        println!("{}\t{}{}", t.id, t.title, note);
                    }
                }
            }
            "complete" => {
                let target = target.as_deref().map(str::trim).filter(|s| !s.is_empty())
                    .ok_or("task complete 要给任务 id：tba task complete <task_id>")?;
                let task_id = parse_task_ref(target);
                if task_id.is_empty() { return Err("没解析出 task_id".into()); }
                let r = task_complete(&store, &task_id)?;
                println!("task_id: {}", r.task_id);
                println!("状态: 已完成");
            }
            other => return Err(format!("未知 task 动作「{other}」；可用 new / list / complete")),
        },
        Cmd::Take { target, agent } => {
            let agent = agent.unwrap_or_else(current_agent);
            let r = take(&store, &target, &agent)?;
            for w in &r.warnings {
                eprintln!("警告: {w}");
            }
            if r.existed {
                println!("该任务已被领取，直接复用原 claim（幂等）：");
            }
            let c = &r.claim;
            println!("task_id: {}", c.task_id);
            println!("task_name: {}", c.task_name);
            println!("project:   {}", c.project_id);
            println!("状态:      {} -> {}", c.stage_from, c.stage_to);
            println!(
                "看板列:    {} -> {}",
                if c.tasklist_from.is_empty() {
                    "(未知)"
                } else {
                    &c.tasklist_from
                },
                r.list_now
            );
            // 把任务正文一起打出来，agent 不用再查一次。
            let mut ctx = Ctx::new(store.clone(), false)?;
            if let Ok(t) = ctx.task_info(&c.task_id) {
                if !t.content.trim().is_empty() {
                    println!("\n---- 任务正文 ----\n{}", t.content);
                }
            }
            println!("\n接单完成。做完必须交回用户：tba ask {} --done（后台常驻监听，收到回复自动唤起会话；本轮回复可正常结束）", c.task_id);
            println!("自定义问题用: tba ask {} -q \"...\"（选项从 3 起编号，1/2 是系统保留号）  |  放弃用: tba release {}", c.task_id, c.task_id);
        }
        Cmd::Start { .. } => {
            eprintln!("tba start 已废弃：派活走 `tba_dispatch({{tag,title,brief}})`。");
            return Ok(());
        }
        Cmd::Ask {
            claim_id,
            question,
            done,
            no_wait: _,
            off,
            text,
            usage,
            silent,
        } => {
            let q_result = if done {
                Ok(DONE_QUESTION.to_string())
            } else {
                question.ok_or(
                    "要给问题：`-q \"...\"`（自定义选项从 3 起编号，1/2 是系统保留号），或者加 `--done` 用标准的「做完了请确认」三选项",
                )
                .map_err(str::to_string)
            };
            let q = match q_result {
                Ok(q) => q,
                // 参数错误也算失败：stdout 只回 fail，详情仍走 stderr + 非零退出码。
                Err(e) => return status_only(Err(e)),
            };
            // 直连模式：不写任务、不发信、不阻塞。问题直接打到 stdout，
            // 由 agent 在对话框里问——用户就在这儿回，不用跑去 Teambition。
            if off {
                println!("{q}");
                eprintln!(
                    "直连模式（--off）：问题没写进 Teambition、没发邮件、不阻塞。\
                     直接把上面的问题问用户，拿到回答继续。"
                );
                let _ = std::io::stdout().flush();
                return Ok(());
            }
            status_only((|| {
                // 省略 task_id 时从当前会话解析目标；解析不到就报错，绝不新建 task。
                let claim_id = match claim_id {
                    Some(id) => id,
                    None => implicit_ask_target(&store)?,
                };
                let claim_id = resolve_task_target(&store, &claim_id)?;
                // 只有真正提问 -q 才发邮件；--done / --silent 只写备注+改状态+同步「待回复」字段。
                let send_mail = !done && !silent;
                let _c = ask_with_report(
                    &store,
                    &claim_id,
                    &q,
                    text.as_deref(),
                    usage.as_deref(),
                    send_mail,
                )?;
                Ok(())
            })())?;
        }
        Cmd::Lead { action, target, text, file, auto } => {
            if action == "collect" {
                let target = target.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let msg = match target {
                    Some(t) => crate::collect::lead_collect_one(&store, t, auto)?,
                    None => match crate::collect::lead_collect_all(&store)? {
                        Some(_) => "已把本会话所有已 OK 未上报的子任务汇总成一条 lead report。".to_string(),
                        None => "本会话没有待上报的子任务（子代理写完 --done 报告再 collect）。".to_string(),
                    },
                };
                println!("{msg}");
            } else if action == "start" {
                // 标题固定为 lead: <DSH_SESSION_ID>；--text 保留兼容但不再参与标题，
                // 避免把项目名/agent 名写进 lead task 标题。
                let title = crate::ops::lead_title();
                // lead_start 内部按当前会话去重（已有活动 lead 就直接复用），并处理
                // 别的会话占同名标题的冲突。
                let r = lead_start(&store, &title)?;
                for w in &r.warnings {
                    eprintln!("警告: {w}");
                }
                if r.existed {
                    println!(
                        "已复用本次会话的 lead 任务（不同标题也不会新建）：{}  task_id: {}  链接: {}",
                        r.claim.task_name,
                        r.claim.task_id,
                        crate::ops::task_url(&r.claim.task_id)
                    );
                } else {
                    println!(
                        "已建 lead 任务：{}  task_id: {}  链接: {}",
                        r.claim.task_name,
                        r.claim.task_id,
                        crate::ops::task_url(&r.claim.task_id)
                    );
                }
            } else if matches!(action.as_str(), "report" | "say" | "ask") {
                status_only((|| {
                    let content = if let Some(t) = text {
                        t
                    } else if let Some(path) = file {
                        std::fs::read_to_string(&path)
                            .map_err(|e| format!("读 {path} 失败: {e}"))?
                    } else {
                        let mut s = String::new();
                        std::io::stdin()
                            .read_to_string(&mut s)
                            .map_err(|e| format!("读 stdin 失败: {e}"))?;
                        s
                    };
                    let _c = lead_report(&store, &content)?;
                    Ok(())
                })())?;
            } else {
                return Err(format!(
                    "未知 lead 动作 {action:?}。可选：start | collect [aN] [--auto] | report（别名 say/ask）"
                ));
            }
        }
        Cmd::Reply { claim_id } => {
            let claim_id = resolve_task_target(&store, &claim_id)?;
            let (c, replies) = resume(&store, &claim_id)?;
            println!(
                "任务「{}」已改回「{}」，看板列「{}」。",
                c.task_name,
                STAGE_DOING,
                store.load_config().tasklist_claim
            );
            if replies.is_empty() {
                println!("\n（还没读到你的新评论。可能你还没回复，或回复时间早于提问时间。）");
            } else {
                println!("\n---- 你的回复 ----");
                for r in &replies {
                    println!("[{}] {}\n{}", r.created, r.author, r.text);
                }
            }
        }
        Cmd::Hello { name } => {
            let (tag, path) = set_session(name.as_deref())?;
            println!("会话标识: {tag}");
            println!("已写入:   {}", path.to_string_lossy());
            println!(
                "\n之后本目录下所有 tb 命令自动用这个标识（也可以用 TBA_AGENT 环境变量覆盖）。\n\
                 同一目录要跑多个会话，用 tba hello --name wb-a / --name wb-b 分别指定，\n\
                 否则两个会话会共用一个标识，会话存活判定会互相顶。"
            );
        }
        Cmd::Inbox { agent } => {
            let list = inbox(&store, agent.as_deref());
            if list.is_empty() {
                println!("没有任务在等你回复。");
            } else {
                println!("{} 条任务在等你回复（等得最久的在前）:\n", list.len());
                for c in &list {
                    let ask_at = store.ask_at(&c.task_id);
                    let ago = human_age(crate::store::age_secs(&ask_at));
                    // 等待心跳停了 = agent 没在等（丢后台 / 进程没了）。
                    let broken = match store.wait_age(&c.task_id) {
                        Some(a) => a > ORPHAN_WAIT_SECS,
                        None => crate::store::age_secs(&ask_at) > ORPHAN_WAIT_SECS * 2,
                    };
                    println!(
                        "• {}  [{}]{}",
                        c.task_name,
                        c.task_id,
                        if broken { "  ⚠ 等待中断（没人在等）" } else { "" }
                    );
                    println!("  等了 {ago}  ·  会话 {}", c.agent);
                    if !c.question.trim().is_empty() {
                        println!("  问题: {}", c.question.lines().next().unwrap_or(""));
                    }
                    println!("  {}", task_url(&c.task_id));
                    println!();
                }
                println!(
                    "在 Teambition 或邮件里回复后：\n  \
                     那个会话如果还卡在 `tba ask`，会自动收到回复继续；\n  \
                     已经断了就手动 `tba reply <task_id>` 看一眼。"
                );
            }
        }
        Cmd::Wait {
            claim_id,
            timeout,
            interval,
            once,
            off,
            listen,
        } => {
            // 直连模式没有「等 Teambition 回复」这回事，直接返回别让人干等。
            if off {
                eprintln!(
                    "直连模式（--off）：不轮询 Teambition。要等用户回答就直接在对话里问。"
                );
                return Ok(());
            }
            let claim_id = claim_id.ok_or("要给任务 id：`tba wait <task_id>`")?;
            let claim_id = resolve_task_target(&store, &claim_id)?;
            if listen {
                // detached 监听本体：只有用户回 1 / 别处收尾才退出。
                run_wait_block(&store, &claim_id, timeout, interval, true, true)?;
            } else if once {
                // --once 老路径：单轮到点退出码 2，收到一条回复就返回。
                run_wait_block(&store, &claim_id, timeout, interval, false, false)?;
            } else {
                // 监听由 tba serve 的 WatchAggregator 统一托管，wait 不再 spawn 独立进程。
            }
        }
        Cmd::Events { claim, limit, full } => {
            // 对外传 task_id；事件里存的是内部 claim_id，这里反解。
            // 台账里已经没有的旧 claim 原样传下去，仍能翻出历史事件。
            let claim = claim.map(|s| {
                if s.trim().is_empty() { s } else { resolve_task_target(&store, &s).unwrap_or(s) }
            });
            let rows = crate::events::recent(
                &store.root,
                limit.unwrap_or(20),
                claim.as_deref(),
            );
            if rows.is_empty() {
                println!("还没有记录到执行中收到的回复。");
            } else if full {
                for e in &rows {
                    println!("[{}] {} 来源={}\n  {}", &e.ts, display_task_id(&store, &e.task_id), &e.source, &e.text);
                }
                println!("\n共 {} 条。`tba events` 只列出，不改任务状态。", rows.len());
            } else {
                for e in &rows {
                    let hhmm = e.ts.get(11..16).unwrap_or(&e.ts);
                    let tag = if e.action.is_empty() { "free" } else { &e.action };
                    let mark = if e.handled { " [handled]" } else { "" };
                    println!(
                        "[{}] {} {} [{}] {}字{} \"{}\"",
                        hhmm,
                        display_task_id(&store, &e.task_id),
                        e.source,
                        tag,
                        if e.len == 0 { e.text.chars().count() } else { e.len },
                        mark,
                        crate::events::summary(&e.text, 40)
                    );
                }
                println!("\n共 {} 条。默认只出分流卡；`tba events --full 看原文`。不改任务状态。", rows.len());
            }
        }
        Cmd::Beat { .. } => {
            println!("心跳已取消，无需 beat");
        }
        Cmd::Note {
            claim_id,
            text,
            file,
        } => {
            // 内容优先取 --file（长会话记录通常是文件），否则 --text。
            let body = match (&file, &text) {
                (Some(f), _) => {
                    std::fs::read_to_string(f).map_err(|e| format!("读文件失败 {f}: {e}"))?
                }
                (None, Some(t)) => t.clone(),
                (None, None) => {
                    return Err("要给内容：--text \"...\" 或 --file 路径".to_string())
                }
            };
            let claim_id = resolve_task_target(&store, &claim_id)?;
            println!("{}", append_note(&store, &claim_id, &body)?);
        }
        Cmd::Mail { action, arg } => {
            let cfg = store.load_config();
            match action.as_str() {
                "status" => {
                    println!("SMTP: {}:{} 用户={} 发件人显示名={}（地址一律用账号 {}） 收件人={}",
                        if cfg.smtp_host.is_empty() { "(未配)" } else { &cfg.smtp_host },
                        cfg.smtp_port,
                        if cfg.smtp_user.is_empty() { "(未配)" } else { &cfg.smtp_user },
                        if cfg.smtp_from.is_empty() { "(用账号)" } else { &cfg.smtp_from },
                        if cfg.smtp_user.is_empty() { "(未配)" } else { &cfg.smtp_user },
                        if cfg.mail_to.is_empty() { "(未配)" } else { &cfg.mail_to });
                    println!("IMAP: {}:{}", if cfg.imap_host.is_empty() { "(未配，收不到回信)" } else { &cfg.imap_host }, cfg.imap_port);
                    println!("到「待回复」自动发信: {}", if cfg.mail_on_ask { "开" } else { "关" });
                    println!("能发信: {} / 能收信: {}", mail::can_send(&cfg), mail::can_receive(&cfg));
                    println!(
                        "等待: --once 单轮最长 {} 秒 · 评论轮询 {} 秒 · 邮件轮询 {} 秒（常驻模式不超时；GUI 设置页可改）",
                        cfg.wait_timeout_secs, cfg.wait_interval_secs, cfg.mail_poll_secs
                    );
                }
                "test" => {
                    mail::send(&cfg, "[TB] 测试邮件", "这是一封 tba 测试邮件。收到即表示 SMTP 配置可用。", None)?;
                    println!("已发送测试邮件到 {}", cfg.mail_to);
                }
                "check" => {
                    let msgs = mail::fetch_replies(&cfg, "[TB")?;
                    if !msgs.is_empty() {
                        for m in &msgs {
                            println!("---- 回信 ----\n{m}\n");
                        }
                        println!("共 {} 封回信。", msgs.len());
                    } else {
                        println!("没有匹配到回信（未读 + 主题/正文带 [TB…] 标记）。");
                        // 光说「没有」没法定位，顺手把最近几封列出来：
                        // 能看到「信到了但标记不对」和「信根本没到」的区别。
                        match mail::recent(&cfg, 5) {
                            Ok(rows) if !rows.is_empty() => {
                                println!("\nINBOX 最近 {} 封（核对是不是标记对不上）:", rows.len());
                                for r in rows {
                                    println!("  #{} {}", r.uid, r.subject);
                                    if !r.snippet.is_empty() {
                                        println!("       {}", r.snippet);
                                    }
                                }
                            }
                            Ok(_) => println!("INBOX 是空的——确认客户回的是 {} 这个信箱。", cfg.smtp_user),
                            Err(e) => println!("（顺带读最近邮件也失败了: {e}）"),
                        }
                    }
                }
                "resend" => {
                    let cid = arg.ok_or(
                        "要给任务 id：`tba mail resend <task_id>`（用 tba inbox 查）",
                    )?;
                    let cid = resolve_task_target(&store, &cid)?;
                    let to = resend_mail(&store, &cid)?;
                    println!("已重发通知邮件到 {to}（正文带完整任务备注）");
                }
                other => {
                    return Err(format!("不认识的邮件动作: {other}（可用 status / test / check / resend）"))
                }
            }
        }
        Cmd::Raw { tool, args, list } => {
            // 调试口：直接调任意 Teambition MCP 工具，打印原始 JSON。
            // 存在的意义是「查接口不用改代码」——Teambition 的字段语义经常跟
            // 名字对不上（note 落到标题就是例子），实测比读文档快。
            let mut ctx = Ctx::new(store.clone(), false)?;
            if list || tool.is_empty() {
                let mut names: Vec<&str> = ctx.tb.tools.iter().map(|t| t.name.as_str()).collect();
                names.sort();
                println!("共 {} 个工具:", names.len());
                for n in names {
                    println!("  {n}");
                }
                return Ok(());
            }
            let a: serde_json::Value = match args {
                Some(s) => serde_json::from_str(&s)
                    .map_err(|e| format!("--args 不是合法 JSON: {e}"))?,
                None => serde_json::json!({}),
            };
            let res = ctx.tb.call(&tool, a)?;
            println!("{}", serde_json::to_string_pretty(&res).unwrap_or_default());
        }
        Cmd::Release { claim_id, reason } => {
            let claim_id = resolve_task_target(&store, &claim_id)?;
            let c = release(&store, &claim_id, reason.as_deref().unwrap_or(""))?;
            // 列移不动：Teambition 的 MCP 没有移列工具（move_to_list 映射为空），
            // 所以只能说状态改回了，列得用户自己拖。以前这里写「+ 列1」，是骗人的。
            println!(
                "任务「{}」已退回队列：状态改回「{}」，看板列请手动拖到「{}」。",
                c.task_name,
                STAGE_TODO,
                store.load_config().tasklist_queue
            );
        }
        Cmd::Sweep { force } => {
            let done = sweep(&store, force)?;
            if done.is_empty() {
                println!("没有需要回收的会话。");
            }
            for m in done {
                println!("{m}");
            }
        }
        Cmd::Done { claim_id } => {
            let claim_id = resolve_task_target(&store, &claim_id)?;
            // lead 任务回 1 收尾要连带同会话子任务（跟邮件回 1 的 dispatch_reply 一致）。
            finalize_lead_on_cli_done(&store, &claim_id);
            let c = finish(&store, &claim_id, STAGE_DONE)?;
            println!("任务「{}」已转为「已解决」。task_id: {}", c.task_name, c.task_id);
        }
        Cmd::Close { claim_id } => {
            let claim_id = resolve_task_target(&store, &claim_id)?;
            let c = finish(&store, &claim_id, STAGE_CLOSED)?;
            println!("任务「{}」已转为「{STAGE_CLOSED}」。task_id: {}", c.task_name, c.task_id);
        }
        Cmd::Prompt {
            project,
            name,
            task,
            task_file,
            init,
        } => {
            // 项目接入文案：只输出指令，不解析、不新建项目——建不建由 agent 自己判断。
            // 不给 --name 就让 agent 用仓库目录名当项目名。
            if init {
                print!("{}", crate::ops::init_prompt(&store, name.as_deref()));
                return Ok(());
            }
            let mut ctx = Ctx::new(store.clone(), false)?;
            // 项目解析：--project 优先；--name 给了就允许新建；都没给则靠 .tba/project 绑定。
            let (p, created) =
                ctx.ensure_project(name.as_deref(), project.as_deref(), name.is_some())?;
            if created {
                eprintln!(
                    "已在 Teambition 新建项目「{}」（{}）",
                    p.name, p.id
                );
            }
            if created || name.is_some() {
                let _ = write_project_binding(&p.id);
            }
            if created {
                if let Ok(all) = ctx.list_projects() {
                    let _ = store.save_projects_cache(
                        &all.iter()
                            .map(|x| (x.id.clone(), x.name.clone()))
                            .collect::<Vec<_>>(),
                    );
                }
            }
            let project = p.id;
            let name = p.name;

            // 组装「本次任务」。标题优先 --task 的首行，正文优先 --task-file。
            let mut title = String::new();
            let mut body = String::new();
            if let Some(t) = &task {
                if let Some(h) = first_heading(t) {
                    title = h;
                }
                body = t.clone();
            }
            if let Some(f) = &task_file {
                let s = std::fs::read_to_string(f).map_err(|e| format!("读文件失败: {e}"))?;
                if title.is_empty() {
                    title = first_heading(&s).unwrap_or_else(|| {
                        std::path::Path::new(f)
                            .file_stem()
                            .map(|x| x.to_string_lossy().to_string())
                            .unwrap_or_else(|| "本次任务".to_string())
                    });
                }
                body = s;
            }
            let draft = if body.trim().is_empty() && task.is_none() && task_file.is_none() {
                None
            } else {
                if title.is_empty() {
                    return Err(
                        "--task / --task-file 里没找到任务标题。给首行是 `# 标题` 的正文即可"
                            .to_string(),
                    );
                }
                // 正文落盘：文案里只给路径，agent 用 --file 引用，不用手抄长正文。
                let path = save_task_draft(&store, &title, &body)?;
                Some(TaskDraft {
                    title,
                    body,
                    body_path: path,
                })
            };
            print!(
                "{}",
                agent_prompt(&store, &project, &name, draft.as_ref())?
            );
        }
        Cmd::Memory {
            project,
            append,
            file,
            section,
            overwrite,
            force,
            on,
            off,
            status,
            local,
            import_local,
            init,
        } => {
            let mut m = store.load_tb_memory(&project);
            // 建记忆状态 + 检查。幂等，可反复跑。
            if init {
                println!("记忆状态: {}", ensure_memory_state(&store, &project)?);
                println!();
                print!("{}", project_memory_status(&store, &project)?);
                return Ok(());
            }
            // 开关。关掉不删任何东西——记忆任务还在，只是 tb 不读了。
            if on {
                m.enabled = true;
                store.save_tb_memory(&project, &m)?;
                println!("已启用本项目的 tb 共享记忆。");
                println!(
                    "记忆 = 状态为「{}」的普通任务：一条记忆一条任务，正文在备注里。",
                    m.state()
                );
                println!(
                    "⚠️ 建议同时关闭各 agent 自带的记忆（如 WorkBuddy 的 .workbuddy-ai/memory/MEMORY.md），\n\
                     否则两份记忆会打架。tb 不会代你改它们的文件。"
                );
                println!("开工文案里会自动加一句「开工先读项目记忆」。");
                return Ok(());
            }
            if off {
                m.enabled = false;
                store.save_tb_memory(&project, &m)?;
                println!("已关闭本项目的 tb 共享记忆。");
                println!(
                    "记忆任务仍在（状态为「{}」），没有删除。重新打开用 tba memory --on。",
                    m.state()
                );
                return Ok(());
            }
            if status {
                print!("{}", project_memory_status(&store, &project)?);
                return Ok(());
            }
            if local {
                let files = store.read_memory(&project);
                if files.is_empty() {
                    println!(
                        "本地记忆目录为空。目录: {}",
                        store.memory_dir(&project).display()
                    );
                }
                for (name, content) in files {
                    println!("===== {name} =====");
                    println!("{content}");
                }
                return Ok(());
            }
            if import_local {
                println!("{}", import_local_memory(&store, &project)?);
                return Ok(());
            }
            // 写：--overwrite 覆盖整节；--append / --file 追加一条。
            if let Some(text) = overwrite {
                println!(
                    "{}",
                    overwrite_memory(&store, &project, &section, &text, force)?
                );
                return Ok(());
            }
            // 内容优先取 --file（长文本走文件），否则 --append。
            let body = match (&file, &append) {
                (Some(f), _) => {
                    std::fs::read_to_string(f).map_err(|e| format!("读文件失败 {f}: {e}"))?
                }
                (None, Some(t)) => t.clone(),
                (None, None) => String::new(),
            };
            if body.trim().is_empty() {
                // 都没给 = 读。开关关着会报错（不静默返回空）。
                let pm = read_project_memory(&store, &project)?;
                if pm.text.trim().is_empty() {
                    println!("（记忆任务都是空的。条目数: {}）", pm.entries.len());
                } else {
                    println!("{}", pm.text.trim_end());
                }
                return Ok(());
            }
            println!(
                "{}",
                append_memory(&store, &project, &section, &body, force)?
            );
        }
        Cmd::Tools {
            refresh,
            json,
            overrides,
        } => {
            let ctx = Ctx::new(store.clone(), refresh)?;
            if overrides {
                print!("{}", ctx.map.overrides_toml());
                return Ok(());
            }
            if json {
                // 完整 schema，用来排查参数问题
                println!("[");
                for (i, t) in ctx.tb.tools.iter().enumerate() {
                    let comma = if i + 1 == ctx.tb.tools.len() { "" } else { "," };
                    println!(
                        "  {{\"name\":{},\"description\":{},\"inputSchema\":{}}}{}",
                        serde_json::to_string(&t.name).unwrap_or_default(),
                        serde_json::to_string(&t.description).unwrap_or_default(),
                        serde_json::to_string(&t.input_schema).unwrap_or_default(),
                        comma
                    );
                }
                println!("]");
                return Ok(());
            }
            println!("MCP 工具 ({} 个):", ctx.tb.tools.len());
            for t in &ctx.tb.tools {
                println!("  {}\t{}", t.name, t.description);
            }
            println!("\n角色识别结果:");
            for (role, tool) in ctx.map.summary() {
                println!("  {role}\t{tool}");
            }
            // 手写的覆盖值过期时不能静默：这类问题表现为「某个命令单独坏掉」，
            // 报错只说找不到角色，很难联想到 config 里那行旧名字。
            if !ctx.map.stale_overrides.is_empty() {
                println!("\n⚠ config.toml [tool_overrides] 里这些名字在当前工具集里不存在，已忽略：");
                for (role, tool) in &ctx.map.stale_overrides {
                    println!("  {role} = \"{tool}\"");
                }
                println!("  跑 `tba tools --overrides` 拿一份可用的片段覆盖掉它们。");
            }
        }
        Cmd::Serve => {
            let enabled = mcp_serve_enabled(std::env::var("TBA_ENABLE_MCP").ok().as_deref());
            if !enabled {
                return Err(MCP_DISABLED_MESSAGE.to_string());
            }
            crate::mcp_server::serve(&store)?;
        }
        Cmd::Mcp { install } => {
            if install {
                println!("{}", mcp_install()?);
            } else {
                println!(
                    "把下面这段加进 agent 的 MCP 配置（每台设备配一次）：\n\n{}\n\n\
                     本机一键写入 WorkBuddy：`tba mcp --install`\n\
                     工具列表由 MCP 协议自动下发，不用手记名字。",
                    mcp_snippet()
                );
            }
        }
        Cmd::Onboard => {
            onboard(&store)?;
        }
        Cmd::Clear => {
            clear(&store)?;
        }
        Cmd::Ui => {
            crate::ui::run(&store)?;
        }
        Cmd::Shot {
            out,
            title,
            hwnd,
            level,
        } => {
            println!(
                "{}",
                crate::shot::capture(&out, title.as_deref(), hwnd, &level)?
            );
        }
        Cmd::Get => {}
        Cmd::Doctor => {
            println!("{}", doctor(&store));
        }
        Cmd::AgentMap => {
            agent_map(&store)?;
        }
        Cmd::Mortis => {
            let sid = std::env::var("DSH_SESSION_ID").unwrap_or_default();
            let sid = sid.trim();
            if sid.is_empty() {
                return Err("DSH_SESSION_ID 未设置：tba mortis 必须在 DSH 会话里跑。".to_string());
            }
            let repo_str = resolve_mortis_repo(&store)?;
            let repo = std::path::PathBuf::from(&repo_str);
            let node = resolve_mortis_node(&store)?;
            let tba_exe = std::env::current_exe()
                .map_err(|e| format!("取当前 exe 路径失败: {e}"))?;
            let tmp = repo.join(".tmp");
            std::fs::create_dir_all(&tmp)
                .map_err(|e| format!("建日志目录 {} 失败: {e}", tmp.display()))?;

            // 1) bridge：挂在 tba mortis 进程树里（非脱离）。MORTIS_RECONNECT_MS=10000
            //    让 bridge 连不上时每 10 秒重连一次（脚本读取该变量）。
            let mut child: Option<std::process::Child> = None;
            if let Some(pid) = find_dsh_bridge_pid(sid) {
                println!("skip mortis-bridge (already running pid={pid}, DSH job)");
            } else {
                let out = std::fs::File::create(tmp.join("mortis-bridge.out.log"))
                    .map_err(|e| format!("建 bridge stdout 日志失败: {e}"))?;
                let err = std::fs::File::create(tmp.join("mortis-bridge.err.log"))
                    .map_err(|e| format!("建 bridge stderr 日志失败: {e}"))?;
                let mut c = std::process::Command::new(&node);
                c.arg(repo.join("scripts/mortis-session-bridge.mjs"))
                    .arg("--session-id")
                    .arg(sid)
                    .current_dir(&repo)
                    .env("DSH_SESSION_ID", sid)
                    .env("MORTIS_RECONNECT_MS", "10000")
                    .stdout(out)
                    .stderr(err);
                crate::proc::hide(&mut c);
                let spawned = c
                    .spawn()
                    .map_err(|e| format!("启动 DSH 托管 bridge 失败（node={node}）: {e}"))?;
                println!("started dsh-managed mortis-bridge pid={}", spawned.id());
                child = Some(spawned);
            }

            // 2) tba sub：也挂在 tba mortis 进程树里（非脱离），幂等。
            let mut sub_child: Option<std::process::Child> = None;
            if let Some(pid) = find_tba_sub_pid() {
                println!("skip tba-sub (already running pid={pid})");
            } else {
                let out = std::fs::File::create(tmp.join("tba-sub.out.log"))
                    .map_err(|e| format!("建 tba sub stdout 日志失败: {e}"))?;
                let err = std::fs::File::create(tmp.join("tba-sub.err.log"))
                    .map_err(|e| format!("建 tba sub stderr 日志失败: {e}"))?;
                let mut c = std::process::Command::new(&tba_exe);
                c.arg("sub")
                    .current_dir(&repo)
                    .env("DSH_SESSION_ID", sid)
                    .stdout(out)
                    .stderr(err);
                crate::proc::hide(&mut c);
                let spawned = c
                    .spawn()
                    .map_err(|e| format!("启动 tba sub 失败（exe={}）: {e}", tba_exe.display()))?;
                println!("started dsh-managed tba-sub pid={}", spawned.id());
                sub_child = Some(spawned);
            }

            println!("done. session={sid}");

            // 3) 保活：同时管 bridge / sub 两个子进程，任一掉线就报错退出后台 job。
            //    新起的用 Child::try_wait，已有的用 PID 轮询，统一 5 秒一轮。
            let mut bridge_child = child;
            loop {
                let bridge_alive = match &mut bridge_child {
                    Some(c) => c.try_wait().map_err(|e| format!("查 bridge 状态失败: {e}"))?.is_none(),
                    None => find_dsh_bridge_pid(sid).is_some(),
                };
                let sub_alive = match &mut sub_child {
                    Some(c) => c.try_wait().map_err(|e| format!("查 tba sub 状态失败: {e}"))?.is_none(),
                    None => find_tba_sub_pid().is_some(),
                };
                if !bridge_alive {
                    return Err(format!("bridge（sid={sid}）已退出，tba mortis 保活结束。"));
                }
                if !sub_alive {
                    return Err("tba sub 已退出，tba mortis 保活结束。".to_string());
                }
                std::thread::sleep(std::time::Duration::from_secs(5));
            }
        }

        // where / paths：报本机已配好的工具路径 + 来源。
        // 复用 toolchain::resolve / git::git_prog / gitbutler::detect，不重新扫盘。
        Cmd::Where => {
            let tc = crate::toolchain::resolve(&store);
            let mark = |ok: bool| if ok { "✓" } else { "✗" };
            let (bin_ok, lib_ok, sdk_ok) = crate::toolchain::verify(&tc.tc);
            let bin = if tc.tc.msvc_bin.trim().is_empty() {
                "(未指定)".to_string()
            } else {
                format!("{} {}", tc.tc.msvc_bin.trim(), mark(bin_ok))
            };
            let lib = if tc.tc.msvc_lib.trim().is_empty() {
                "(未指定)".to_string()
            } else {
                format!("{} {}", tc.tc.msvc_lib.trim(), mark(lib_ok))
            };
            let sdk = if tc.tc.winsdk_libs.trim().is_empty() {
                "(未指定)".to_string()
            } else {
                format!("{} {}", tc.tc.winsdk_libs.trim(), mark(sdk_ok))
            };
            println!("MSVC  bin:    {}  (来源: {})", bin, tc.source.label());
            println!("MSVC  lib:    {}  (来源: {})", lib, tc.source.label());
            println!("WinSDK lib:  {}  (来源: {})", sdk, tc.source.label());
            let prog = crate::git::git_prog();
            let gsrc = crate::git::git_source();
            match crate::gitbutler::git_available() {
                Some(v) => println!("git:        {} ({})  (来源: {})", prog, v, gsrc),
                None => println!("git:        {} (未检测到版本)  (来源: {})", prog, gsrc),
            }
            let gb = crate::gitbutler::detect(&store);
            match &gb.path {
                Some(p) => println!(
                    "GitButler: {}  (来源: {})",
                    p.display(),
                    gb.source.map(|s| s.label()).unwrap_or("?")
                ),
                None => println!("GitButler: (未检测到)"),
            }
        }

        Cmd::Git {
            action,
            message,
            branch,
            land,
            tag,
            name,
            private,
            remote,
            dry,
        } => match action.as_str() {
            "status" | "st" => println!("{}", crate::git::status()?),
            "main" | "push" | "update" => println!(
                "{}",
                crate::git::main_push(message.as_deref(), branch.as_deref(), land, dry)?
            ),
            "create" | "new" => println!(
                "{}",
                crate::git::create_repo(name.as_deref(), private, &remote, dry)?
            ),
            "tag" => {
                let t = tag
                    .as_deref()
                    .ok_or("git tag 需要 --tag v1.2.3（或用 tba release）")?;
                println!("{}", crate::git::tag_push(t, message.as_deref(), dry, false)?);
            }
            other => {
                return Err(format!(
                    "未知动作: {other}（可选 status | main | update | create | tag）"
                ))
            }
        },
        Cmd::Publish {
            tag,
            watch,
            repo,
            no_push,
            init,
            force,
            timeout,
        } => {
            if init {
                println!("{}", crate::git::init_workflow(None, force)?);
            } else {
                println!(
                    "{}",
                    crate::git::release(
                        tag.as_deref(),
                        watch,
                        repo.as_deref(),
                        no_push,
                        timeout
                    )?
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{agent_map_advice, current_session_needs_auto_clear, ensure_lead_task_for_sub_startup, lead_session_needs_new_session, mcp_command, mcp_snippet, resolve_advice_n, resolve_mortis_node, resolve_mortis_repo, AUTO_CLEAR_UNCACHED_INPUT_THRESHOLD};
    use crate::config::{STAGE_DOING, STAGE_TODO};
    use crate::ops::{bind_lead_task_id, is_new_sub_session, tests::{lead_test_in_dir, lead_test_restore, test_mcp_stub, tmp_store}};
    use crate::store::Store;

    #[test]
    fn mortis_binding_rejects_invalid_args() {
        assert!(crate::mortis_binding::write_binding(0, "s-2", "", "", "").is_err());
        assert!(crate::mortis_binding::write_binding(2, "   ", "", "", "").is_err());
    }

    #[test]
    fn dsh_host_liveness_detects_exited_process() {
        assert!(super::process_is_alive(std::process::id()));
        #[cfg(windows)]
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "exit", "0"])
            .spawn()
            .unwrap();
        #[cfg(not(windows))]
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap();
        assert!(!super::process_is_alive(pid), "已退出进程不应被当成活 host");
    }

    #[test]
    fn ask_targets_resolve_a_n_without_claim() {
        let store = tmp_store("ask-a6-target");
        assert!(store.load_claims().is_empty());
        store.set_tag_binding("a6", "task-a6", "", "p-1").unwrap();
        assert_eq!(super::resolve_task_target(&store, "a6").unwrap(), "task-a6");
    }

    fn write_ask_projection(dir: &std::path::Path, sid: &str, identity: serde_json::Value) {
        std::fs::create_dir_all(dir).unwrap();
        let v = serde_json::json!({
            "record": { "rows": { "subagent": { "val": { "identity": identity } } } }
        });
        std::fs::write(dir.join(format!("{sid}.json")), v.to_string()).unwrap();
    }

    #[test]
    fn ask_without_target_resolves_subagent_task_from_projection() {
        let store = tmp_store("ask-implicit-subagent");
        store.set_tag_binding("a26", "task-a26", "session-lead", "p-1").unwrap();
        store.fill_tag_child_session("task-a26", "sub-sid-1");
        let dir = store.root.join("projcache");
        write_ask_projection(&dir, "sub-sid-1", serde_json::json!({ "label": "a26: 两件事" }));
        assert_eq!(
            super::subagent_task_for_session(&store, &dir, "sub-sid-1"),
            Some(Ok("task-a26".to_string()))
        );
        assert!(store.load_claims().is_empty(), "解析目标不该新建 task");
    }

    #[test]
    fn ask_without_target_lead_reads_binding_and_never_creates_task() {
        let store = tmp_store("ask-implicit-lead");
        let dir = store.root.join("projcache");
        write_ask_projection(&dir, "session-lead-1", serde_json::json!({}));
        assert_eq!(
            super::subagent_task_for_session(&store, &dir, "session-lead-1"),
            None,
            "lead 投影没有子代理身份"
        );
        let binding = store.root.join("lead-sessions").join("session-lead-1.tasks.json");
        std::fs::create_dir_all(binding.parent().unwrap()).unwrap();
        std::fs::write(&binding, r#"{"p-1":"lead-task"}"#).unwrap();
        assert_eq!(
            crate::ops::lead_task_id_for_session(&store, "p-1", "session-lead-1").as_deref(),
            Some("lead-task")
        );
        assert!(store.load_claims().is_empty(), "解析目标不该新建 task");
    }

    #[test]
    fn ask_without_target_subagent_without_binding_is_error() {
        let store = tmp_store("ask-implicit-unbound");
        let dir = store.root.join("projcache");
        write_ask_projection(&dir, "sub-sid-2", serde_json::json!({ "label": "a99: 未绑定" }));
        let got = super::subagent_task_for_session(&store, &dir, "sub-sid-2").expect("应识别为子代理");
        let err = got.expect_err("没绑定就该报错，不新建 task");
        assert!(err.contains("a99") && err.contains("task_id"), "{err}");
        assert!(store.load_claims().is_empty(), "报错路径也不该新建 task");
    }

    #[test]
    fn subagent_brief_is_self_contained() {
        use crate::store::Claim;
        let store = tmp_store("brief-self-contained");
        let claim = Claim {
            claim_id: "clm-test-1".into(), task_id: "t-1".into(), task_name: "测试任务".into(),
            project_id: "p-1".into(), stage_from: STAGE_TODO.into(), stage_to: STAGE_DOING.into(),
            agent: "s-test".into(), cwd: ".".into(),
            created_at: String::new(), updated_at: String::new(), note: String::new(),
            last_note: String::new(), heartbeat_at: String::new(), tasklist_from: "2".into(),
            question: String::new(),
        };
        // 简报由 bridge 从本地 briefs/<task_id>.md 读出注入；内容仍须自包含且只露 task_id。
        let brief = super::subagent_brief(&store, &claim, "测试任务", &[]);
        assert!(brief.contains("测试任务"), "简报含任务标题");
        assert!(brief.contains("t-1"), "简报含 task_id");
        assert!(brief.contains("aN"), "简报含 aN 派活口径");
        assert!(brief.contains("bridge 自动激活 subagent"), "简报含原子派活口径");
        assert!(brief.contains("Final answer: ≤119 chars, conclusion only; no send_message. End turn"), "简报含最终答复英文规则");
        assert!(!brief.contains("<path>") && !brief.contains("详情写文件"), "简报不该再要求详情文件");
        assert!(brief.contains("tba sub"), "简报含常驻监听命令");
        assert!(!brief.contains("clm-test-1"), "简报不该出现内部 claim_id");
        assert!(brief.len() > 100, "简报是自包含全文: {} chars", brief.len());
    }

    #[test]
    fn local_brief_file_roundtrip_and_cleanup() {
        let task_id = "t-brief-roundtrip";
        let path = crate::ops::brief_path(task_id);
        let _ = std::fs::remove_file(&path);
        // 空简报不写文件。
        assert!(crate::ops::write_local_brief(task_id, "  ").is_err());
        assert!(!path.exists());
        // 写完能读回，覆盖写不会残留旧内容；清理后文件消失。
        crate::ops::write_local_brief(task_id, "第一版简报").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "第一版简报");
        crate::ops::write_local_brief(task_id, "第二版简报").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "第二版简报");
        crate::ops::remove_local_brief(task_id);
        assert!(!path.exists());
    }

    #[test]
    fn new_sub_session_detection_uses_session_history() {
        let store = tmp_store("sub-session-detect");
        let key = "w1-s-new";
        assert!(is_new_sub_session(&store, key), "没标记就是首次");
        // 旧痕迹（session/claim/wait）不再影响判定：只看标记。
        let waits = store.waits_dir();
        std::fs::create_dir_all(&waits).unwrap();
        std::fs::write(waits.join("old.session"), "old-session-id").unwrap();
        assert!(is_new_sub_session(&store, key), "session 痕迹不该影响首次判定");
        crate::ops::mark_sub_session_initialized(&store, key);
        assert!(!is_new_sub_session(&store, key), "写标记后不该再清三列");
        // 不同 key（工作区）互不干扰。
        assert!(is_new_sub_session(&store, "w2-s-new"), "别的工作区独立判定");
    }

    // env 和 bridge 都没有 sid 时，sub 启动必须报错而不是建 lead: unknown。
    #[test]
    fn sub_startup_refuses_without_session_id() {
        let _lock = crate::ops::tests::LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("sub-no-session-id");
        let prev_sid = std::env::var("DSH_SESSION_ID").ok();
        let prev_url = std::env::var("DSH_WEB_URL").ok();
        let prev_tok = std::env::var("TBA_BRIDGE_TOKEN").ok();
        std::env::remove_var("DSH_SESSION_ID");
        std::env::remove_var("DSH_WEB_URL");
        std::env::remove_var("TBA_BRIDGE_TOKEN");
        let err = ensure_lead_task_for_sub_startup(&store, "p-test").unwrap_err();
        assert!(err.contains("DSH_SESSION_ID"), "{err}");
        assert!(
            store.load_claims().iter().all(|c| !c.task_name.contains("unknown")),
            "不该留下 lead: unknown 任务"
        );
        match prev_sid {
            Some(v) => std::env::set_var("DSH_SESSION_ID", v),
            None => std::env::remove_var("DSH_SESSION_ID"),
        }
        match prev_url {
            Some(v) => std::env::set_var("DSH_WEB_URL", v),
            None => std::env::remove_var("DSH_WEB_URL"),
        }
        match prev_tok {
            Some(v) => std::env::set_var("TBA_BRIDGE_TOKEN", v),
            None => std::env::remove_var("TBA_BRIDGE_TOKEN"),
        }
    }

    // serve job 没把 DSH_SESSION_ID 带进来时，sub 启动按 cwd 问 bridge 拿 sid 建 lead。
    #[test]
    fn sub_startup_uses_bridge_session_when_env_missing() {
        use std::io::{Read as _, Write as _};
        let _lock = crate::ops::tests::LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for stream in listener.incoming().take(1) {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                assert!(req.starts_with("GET /tba-bridge/session "), "{req}");
                assert!(req.contains("x-tba-workdir:"), "{req}");
                assert!(req.contains("x-tba-bridge-token: test-bridge-token"), "{req}");
                let body = r#"{"ok":true,"sessionId":"session-from-bridge"}"#;
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        });

        let store = tmp_store("sub-bridge-session");
        let _stub = test_mcp_stub(&store);
        let env = lead_test_in_dir(&store, "s-bridge");
        let prev_sid = std::env::var("DSH_SESSION_ID").ok();
        let prev_url = std::env::var("DSH_WEB_URL").ok();
        let prev_tok = std::env::var("TBA_BRIDGE_TOKEN").ok();
        std::env::remove_var("DSH_SESSION_ID");
        std::env::set_var("DSH_WEB_URL", format!("http://127.0.0.1:{port}"));
        std::env::set_var("TBA_BRIDGE_TOKEN", "test-bridge-token");

        let (lead_id, created) = ensure_lead_task_for_sub_startup(&store, "p-test").unwrap();
        assert!(created, "bridge 提供 sid 时应新建 lead");
        let lead = store.load_claims().into_iter()
            .find(|c| c.task_id == lead_id)
            .expect("lead claim 应落盘");
        assert_eq!(lead.task_name, "lead: session-from-bridge");
        assert_eq!(std::env::var("DSH_SESSION_ID").unwrap(), "session-from-bridge");
        server.join().unwrap();

        match prev_sid {
            Some(v) => std::env::set_var("DSH_SESSION_ID", v),
            None => std::env::remove_var("DSH_SESSION_ID"),
        }
        match prev_url {
            Some(v) => std::env::set_var("DSH_WEB_URL", v),
            None => std::env::remove_var("DSH_WEB_URL"),
        }
        match prev_tok {
            Some(v) => std::env::set_var("TBA_BRIDGE_TOKEN", v),
            None => std::env::remove_var("TBA_BRIDGE_TOKEN"),
        }
        lead_test_restore(env);
    }

    // sub 启动路径建/复用 lead：标题固定 lead: <DSH_SESSION_ID>，不走 lead start；命中当前会话就复用。
    #[test]
    fn sub_startup_and_tagged_dispatch_reuse_same_lead() {
        use crate::ops::tests::peer_claim;
        let _lock = crate::ops::tests::LEAD_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let store = tmp_store("sub-bind-lead");
        let _stub = test_mcp_stub(&store);
        let now = chrono::Local::now().to_rfc3339();
        let env = lead_test_in_dir(&store, "s-ensure");
        let prev_sid = std::env::var("DSH_SESSION_ID").ok();
        std::env::set_var("DSH_SESSION_ID", "session-a4-bind");
        let workspace = std::env::current_dir().unwrap().to_string_lossy().to_string();

        let (lead_id, created) = ensure_lead_task_for_sub_startup(&store, "p-test").unwrap();
        assert!(created, "首次该新建 lead");
        let lead = store.active_claims().into_iter()
            .find(|c| c.task_name.starts_with("lead:") && c.agent == "s-ensure")
            .expect("裸 sub 启动该自动建 lead");
        assert_eq!(lead.task_name, "lead: session-a4-bind", "标题必须是 lead: <DSH_SESSION_ID>");
        assert!(lead.active());
        assert_eq!(lead.stage_to, STAGE_DOING);

        // tagged dispatch 路径：同一会话再 bind，不该重复建 lead。
        // sub 启动 helper 调的 bind_lead_task_id_checked 只在远端确认绑定失效/已关闭时才重建。
        let mut claim = peer_claim("clm-dispatch", "子任务", STAGE_DOING, "s-ensure", &now);
        claim.project_id = "p-test".into();
        claim.cwd = workspace;
        store.append_claim(&claim).unwrap();
        let (again, created_again) = bind_lead_task_id(&store, "p-test").unwrap();
        assert_eq!(again, lead_id);
        assert!(!created_again, "同会话已有 lead 时不该重复新建");
        let active_leads = store.active_claims().into_iter()
            .filter(|c| c.task_name.starts_with("lead:") && c.agent == "s-ensure")
            .collect::<Vec<_>>();
        assert_eq!(active_leads.len(), 1, "tagged dispatch 也该只有一条 lead");
        assert_eq!(active_leads[0].claim_id, lead.claim_id);

        match prev_sid {
            Some(v) => std::env::set_var("DSH_SESSION_ID", v),
            None => std::env::remove_var("DSH_SESSION_ID"),
        }
        lead_test_restore(env);
    }

    #[test]
    fn sub_startup_closes_three_columns_only_for_new_session() {
        let store = tmp_store("sub-startup-close");
        let _stub = test_mcp_stub(&store);
        let cfg = store.load_config();
        let list_names = [
            cfg.tasklist_claim.as_str(),
            cfg.tasklist_wait.as_str(),
            cfg.tasklist_done.as_str(),
        ];
        assert!(!list_names.contains(&STAGE_TODO));

        // helper 本身按列名收尾三列；调用处只在 is_new_sub_session 为真时触发一次。
        let msgs = crate::ops::close_tasks_in_lists(&store, "p-test", &list_names);
        assert!(msgs.iter().all(|m| m.contains("失败") || m.contains("批量收尾")), "{msgs:?}");
    }

    /// 同一路径重复加锁必须失败；第一个放掉后第二个能成功。
    /// 防止同会话挂两个 `tba sub` 后台的单例锁就靠这个语义。
    #[test]
    fn lock_path_is_exclusive_and_released_on_drop() {
        let root = std::env::temp_dir().join(format!("tba-sub-lock-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let store = Store { root };
        let sub = store.root.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let path = sub.join("agent-x.lock");

        let first = store
            .lock_path(&path, "测试锁")
            .expect("首个锁应拿到");
        assert!(
            store.lock_path(&path, "测试锁").is_err(),
            "同一路径第二个锁应失败（锁被第一个持有）"
        );
        drop(first);
        let _second = store
            .lock_path(&path, "测试锁")
            .expect("第一个放掉后第二个应能拿到");
        let _ = std::fs::remove_dir_all(&store.root);
    }

    /// try_lock_path 抢不到锁必须立刻失败（< 1s），不重蹈 lock_path 等 10 秒的覆辙。
    #[test]
    fn try_lock_path_fails_fast_when_held() {
        let root = std::env::temp_dir().join(format!("tba-sub-trylock-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let store = Store { root };
        let path = store.root.join("try.lock");

        let first = store
            .try_lock_path(&path, "测试秒退锁")
            .expect("首个锁应拿到");
        let t = std::time::Instant::now();
        assert!(
            store.try_lock_path(&path, "测试秒退锁").is_err(),
            "同一路径第二个锁应立即失败"
        );
        assert!(t.elapsed() < std::time::Duration::from_secs(1), "秒退不能等 10 秒");
        drop(first);
        let _ = std::fs::remove_dir_all(&store.root);
    }

    /// 第二个 sub 先读到空 PID、抢锁失败；首个 sub 在重试等待期间写完 PID 并释放锁。
    /// 有界重试应重读 PID 并接管，而不是立即把成功启动的监听误判成无法接管。
    #[test]
    fn sub_lock_retry_takes_over_when_pid_written_after_first_attempt() {
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::time::Duration;

        let root = std::env::temp_dir().join(format!(
            "tba-sub-lock-race-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let store = Store { root: root.clone() };
        let lock_path = root.join("race.lock");
        let pid_path = root.join("race.pid");
        let _ = std::fs::remove_file(&pid_path);
        let first = store.try_lock_path(&lock_path, "首个 sub").unwrap();

        #[derive(Default)]
        struct Race {
            first: Option<crate::store::MemoryLock>,
            pid_path: std::path::PathBuf,
            kill_calls: usize,
            sleeps: Vec<Duration>,
            released: bool,
        }
        let state = Rc::new(RefCell::new(Race {
            first: Some(first),
            pid_path: pid_path.clone(),
            ..Race::default()
        }));
        let kill_state = state.clone();
        let kill_old = move |pid: &std::path::Path| {
            let mut s = kill_state.borrow_mut();
            s.kill_calls += 1;
            s.released && std::fs::read_to_string(pid).is_ok()
        };
        let sleep_state = state.clone();
        let sleep = move |d: Duration| {
            let mut s = sleep_state.borrow_mut();
            s.sleeps.push(d);
            if !s.released {
                std::fs::write(&s.pid_path, "4242").unwrap();
                s.first.take();
                s.released = true;
            }
        };

        let guard = super::acquire_sub_lock(&store, &lock_path, &pid_path, "race", kill_old, sleep)
            .expect("重试后应接管锁");
        {
            let s = state.borrow();
            assert_eq!(s.kill_calls, 2, "首个 PID 为空，重试后应重读并接管");
            assert_eq!(s.sleeps, vec![Duration::from_millis(200), Duration::from_millis(300)]);
        }
        assert_eq!(std::fs::read_to_string(&pid_path).unwrap(), "4242");
        drop(guard);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 锁始终被占时只做有界重试，然后返回最后一次抢锁错误，不无限等待。
    #[test]
    fn sub_lock_retry_stops_after_bounded_attempts() {
        use std::time::Duration;

        let root = std::env::temp_dir().join(format!(
            "tba-sub-lock-retry-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let store = Store { root: root.clone() };
        let lock_path = root.join("always-held.lock");
        let pid_path = root.join("always-held.pid");
        let first = store.try_lock_path(&lock_path, "首个 sub").unwrap();
        let mut kill_calls = 0usize;
        let mut sleeps = Vec::new();

        let err = match super::acquire_sub_lock(
            &store,
            &lock_path,
            &pid_path,
            "held",
            |_| { kill_calls += 1; false },
            |d| sleeps.push(d),
        ) {
            Ok(_) => panic!("锁始终被占却抢到了"),
            Err(e) => e,
        };

        assert!(err.contains("另一个"), "应返回原始抢锁错误: {err}");
        assert_eq!(kill_calls, super::SUB_LOCK_RETRIES as usize + 1);
        assert_eq!(sleeps, vec![Duration::from_millis(200); super::SUB_LOCK_RETRIES as usize]);
        assert!(!pid_path.exists(), "抢锁失败不应提前写 PID");
        drop(first);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// agent-map 建议只按成本档位分档，绝不返回数字。
    /// resolve_advice_n：默认/各短 key/无效 fallback。
    #[test]
    fn resolve_advice_n_default_keys_and_fallback() {
        let root = std::env::temp_dir().join(format!("tba-advice-n-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let store = crate::store::Store { root: root.clone() };
        let mut cfg = store.load_config();
        assert_eq!(resolve_advice_n(&cfg), 40, "空配置默认 hy4flash");
        for (k, n) in [("hy4flash",40u64),("dsflash",20),("gpt-sol",50),("gpt-astra",100),("gpt-luna",100),("claude-sonnet",50),("claude-opus",50),("claude-haiku",100)] {
            cfg.advice_model = k.to_string();
            assert_eq!(resolve_advice_n(&cfg), n, "key {k} 的 N 错");
        }
        cfg.advice_model = "bogus-model".to_string();
        assert_eq!(resolve_advice_n(&cfg), 40, "无效 key fallback hy4flash");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 同一组 buckets 在不同 N 下分档不同。
    #[test]
    fn advice_differs_by_model_n() {
        let root = std::env::temp_dir().join(format!("tba-advice-model-diff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let child = "child-model";
        std::fs::write(root.join(format!("{child}.json")), serde_json::json!({"record": {"rows": {
            "tokenUsage": {"val": {"last": {"buckets": {"cacheReadTokens": 400_000u64, "uncachedInputTokens": 1_000u64}}}},
            "contextPressure": {"val": {"pressureTokens": 401_000u64, "surfaceTokens": 401_000u64, "sampledSurfaceTokens": 401_000u64}}
        }}}).to_string()).unwrap();
        assert_eq!(agent_map_advice(&root, child, 40), "do not reuse", "eq40=17M → do not reuse");
        assert_eq!(agent_map_advice(&root, child, 20), "can use", "eq20=9M → can use");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 主会话高成本提醒：hy4flash eq>=20k true；低 false；读不到 false。
    #[test]
    fn lead_session_new_session_reminder_thresholds() {
        let wrap = |read: u64, uncached: u64| serde_json::json!({"record": {"rows": {
            "tokenUsage": {"val": {"last": {"buckets": {"cacheReadTokens": read, "uncachedInputTokens": uncached}}}},
            "contextPressure": {"val": {"pressureTokens": read + uncached, "surfaceTokens": read + uncached, "sampledSurfaceTokens": read + uncached}}
        }}});
        assert!(lead_session_needs_new_session(&wrap(600_000, 1_000), 40), "eq>20k 该提醒");
        assert!(!lead_session_needs_new_session(&wrap(100_000, 1_000), 40), "eq<20k 不提醒");
        assert!(!lead_session_needs_new_session(&serde_json::json!({}), 40), "读不到不提醒");
    }

    /// 自动 clear 只按最近一次 uncachedInputTokens > 30k 判定。
    #[test]
    fn auto_clear_threshold_checks_uncached_input_only() {
        let at = serde_json::json!({"uncachedInputTokens": AUTO_CLEAR_UNCACHED_INPUT_THRESHOLD});
        assert!(!current_session_needs_auto_clear(Some(&at)), "等于阈值不清");
        let over = serde_json::json!({"uncachedInputTokens": AUTO_CLEAR_UNCACHED_INPUT_THRESHOLD + 1});
        assert!(current_session_needs_auto_clear(Some(&over)), "超过阈值要清");
        let cached = serde_json::json!({"cacheReadTokens": 1_000_000u64, "uncachedInputTokens": 1_000u64});
        assert!(!current_session_needs_auto_clear(Some(&cached)), "只读缓存不算");
        assert!(!current_session_needs_auto_clear(None), "读不到不清");
        assert!(!current_session_needs_auto_clear(Some(&serde_json::json!({}))), "缺字段不清");
    }

    /// agent-map 建议折叠为 can use / do not reuse 两值；输出无数字。
    #[test]
    fn agent_map_advice_two_values_and_no_numbers() {
        let root = std::env::temp_dir().join(format!("tba-agentmap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let child = "child-x";
        let p = root.join(format!("{child}.json"));
        let cases: [(u64, u64, &str); 5] = [
            (100_000, 1_000, "can use"),       // eq≈5.3k → 旧 resume
            (250_000, 1_000, "do not reuse"),  // eq≈11.8k → 旧 cautious
            (550_000, 1_000, "do not reuse"),  // eq≈24.7k → 旧 rebuild
            (50_000, 25_000, "do not reuse"),  // eq≈27k → 旧 rebuild
            (0, 0, "do not reuse"),            // 无数据 → 旧 unknown
        ];
        for (read, uncached, want) in cases {
            let projected = read + uncached;
            std::fs::write(
                &p,
                serde_json::json!({"record": {"rows": {
                    "tokenUsage": {"val": {"last": {"buckets": {"cacheReadTokens": read, "uncachedInputTokens": uncached}}}},
                    "contextPressure": {"val": {"pressureTokens": projected, "surfaceTokens": projected, "sampledSurfaceTokens": projected}}
                }}}).to_string(),
            )
            .unwrap();
            let got = agent_map_advice(&root, child, 40);
            assert_eq!(got, want, "read={read} uncached={uncached} 建议错: {got}");
            assert!(matches!(got, "can use" | "do not reuse"), "建议只能是两值之一: {got}");
            assert!(!got.chars().any(|c| c.is_ascii_digit()), "建议不能含数字: {got}");
        }
        // 缺字段 / 坏 JSON / 文件缺失 → 旧 unknown 折叠为 do not reuse，不崩。
        std::fs::write(&p, "{}").unwrap();
        assert_eq!(agent_map_advice(&root, child, 40), "do not reuse");
        std::fs::remove_file(&p).unwrap();
        assert_eq!(agent_map_advice(&root, child, 40), "do not reuse");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// compact 后 last 仍高，但 projectedTokens 已降：advice 应按新压力重算。
    #[test]
    fn agent_map_advice_uses_projected_after_compact() {
        let root = std::env::temp_dir().join(format!("tba-agentmap-compact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let child = "child-compact";
        std::fs::write(root.join(format!("{child}.json")), serde_json::json!({"record": {"rows": {
            "tokenUsage": {"val": {"last": {"buckets": {"cacheReadTokens": 400_000u64, "uncachedInputTokens": 1_000u64}}}},
            "contextPressure": {"val": {"pressureTokens": 50_000u64, "surfaceTokens": 50_000u64, "sampledSurfaceTokens": 50_000u64}}
        }}}).to_string()).unwrap();
        assert_eq!(agent_map_advice(&root, child, 40), "can use", "compact 后应按低 projectedTokens 判 can use");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// config.toml 里的 mortis_repo 能被读到（环境变量未设时）。
    #[test]
    fn mortis_repo_reads_config_when_env_unset() {
        if std::env::var("TBA_MORTIS_REPO").is_ok() {
            return;
        }
        let root = std::env::temp_dir().join(format!("tba-mortis-repo-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let store = Store { root };
        let mut cfg = store.load_config();
        cfg.mortis_repo = "C:\\from-config-repo".to_string();
        store.save_config(&cfg).unwrap();
        assert_eq!(resolve_mortis_repo(&store).unwrap(), "C:\\from-config-repo");
        let _ = std::fs::remove_dir_all(&store.root);
    }

    /// mortis_repo 两者都空时给出可操作的报错。
    #[test]
    fn mortis_repo_missing_returns_helpful_error() {
        if std::env::var("TBA_MORTIS_REPO").is_ok() {
            return;
        }
        let root = std::env::temp_dir().join(format!("tba-mortis-repo-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let store = Store { root };
        let err = resolve_mortis_repo(&store).unwrap_err();
        assert!(err.contains("tba config --mortis-repo"), "报错要包含配置用法: {err}");
        assert!(err.contains("TBA_MORTIS_REPO"), "报错要包含环境变量用法: {err}");
        assert!(!err.contains("D:\\dev"), "报错里不能有写死的 D 盘路径: {err}");
        let _ = std::fs::remove_dir_all(&store.root);
    }

    /// mortis_node 显式配置时优先于自动探测。
    #[test]
    fn mortis_node_reads_config_when_env_unset() {
        if std::env::var("TBA_MORTIS_NODE").is_ok() {
            return;
        }
        let root = std::env::temp_dir().join(format!("tba-mortis-node-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let store = Store { root };
        let mut cfg = store.load_config();
        cfg.mortis_node = "C:\\custom\\node.exe".to_string();
        store.save_config(&cfg).unwrap();
        assert_eq!(resolve_mortis_node(&store).unwrap(), "C:\\custom\\node.exe");
        let _ = std::fs::remove_dir_all(&store.root);
    }

    /// serve 默认不可用，只有显式开关才放行；纯函数避免测试改进程环境变量。
    #[test]
    fn mcp_serve_is_disabled_by_default() {
        assert!(!super::mcp_serve_enabled(None));
        assert!(!super::mcp_serve_enabled(Some("true")));
        assert!(!super::mcp_serve_enabled(Some("0")));
        assert!(super::mcp_serve_enabled(Some("1")));
        assert!(super::MCP_DISABLED_MESSAGE.contains("MCP 已禁用，请从 profile 移除 mcp-tba"));
    }

    /// Windows 路径含反斜杠，片段必须是能被客户端直接解析的合法 JSON。
    #[test]
    fn mcp_snippet_is_valid_json_with_abs_command() {
        let v: serde_json::Value =
            serde_json::from_str(&mcp_snippet()).expect("tba mcp 片段必须是合法 JSON");
        let tba = &v["mcpServers"]["tba"];
        assert_eq!(tba["args"][0], "serve");
        assert_eq!(tba["command"], mcp_command());
        assert_ne!(tba["command"], "tba.exe", "别把裸命令写进宿主配置");
        assert!(
            tba["command"]
                .as_str()
                .unwrap()
                .contains(std::path::MAIN_SEPARATOR),
            "command 应该是 exe 绝对路径"
        );
    }
}
