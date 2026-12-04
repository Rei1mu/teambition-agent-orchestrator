use crate::config::{Config, Switches, TbMemory, STAGE_CLOSED, STAGE_DONE, STAGE_DOING, STAGE_TODO, STAGE_WAIT};
use serde::{Deserialize, Serialize};

use std::collections::HashMap;
use std::path::PathBuf;

// 领任务台账的一条记录。
#[derive(Clone, Serialize, Deserialize)]
pub struct Claim {
    pub claim_id: String,
    pub task_id: String,
    pub task_name: String,
    pub project_id: String,
    pub stage_from: String,
    pub stage_to: String,
    pub agent: String,
    pub cwd: String,
    // 生命周期由 Teambition 阶段名 stage_to 表达（进行中/待回复/已解决/已完成/未完成），
    // 不再另存本地 state。旧台账 JSON 里的 state 字段由 serde 自动忽略。
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub note: String,
    // 本次任务最后一次「改了什么/怎么验」的正文。tba note 写入，ask 发邮件只带这一段，
    // 不带累积的整条任务备注。
    #[serde(default)]
    pub last_note: String,
    // 最后一次心跳时间（rfc3339）。running 状态下超过阈值未更新即判定会话断开。
    #[serde(default)]
    pub heartbeat_at: String,
    // 认领时任务所在的看板列名（回滚时回到这里，通常是队列列）。
    #[serde(default)]
    pub tasklist_from: String,
    // 提的问题原文。留档，也用于在会话里回显。
    #[serde(default)]
    pub question: String,
}

// aN -> task_id / owner(lead) session / child session 的本地绑定。
// 不依赖 claim：claim 台账可能被清理，tag 映射必须独立存活。
// 落盘 data/tag-map.json（与 data/briefs、data/lead-sessions 同目录）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TagBinding {
    #[serde(default)]
    pub task_id: String,
    // owner/lead session：创建或显式续派该 aN 时所在会话；不会被子代理 ask 覆盖。
    #[serde(default)]
    pub session_id: String,
    // 子代理自己的 session：首次 ask 时回填；不参与 next_agent_tag 计数。
    #[serde(default)]
    pub child_session_id: String,
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ArchivedTagBinding {
    #[serde(default)]
    pub binding: TagBinding,
    #[serde(default)]
    pub pruned_at: String,
    #[serde(default)]
    pub reason: String,
}

// 邮件水位 + 会话绑定的合并状态。键是 Teambition task_id（历史 clm-... 只读兼容）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TaskState {
    #[serde(default)]
    pub session: String,
    #[serde(default)]
    pub uid: u64,
    #[serde(default)]
    pub uidvalidity: u32,
    // 提问时间（rfc3339）。wait/reply 只读这个时间点之后的用户评论。
    // 按 task_id 键存这里，跟邮件水位同一份文件、同一次原子写。
    #[serde(default)]
    pub ask_at: String,
    // 提问人：lead / subagent:aN；ask 落盘，wake_payload 原样带出。
    #[serde(default)]
    pub ask_by: String,
    // 子代理标签（aN / agent-N）。替代旧的 claim.note 存 tag。
    #[serde(default)]
    pub tag: String,
    // 远端拒绝 parentTaskId 时本地记下的父任务 id（供 lead 回 1 联动收尾）；
    // 正常挂父不写这里，远端 task.query 是权威来源。
    #[serde(default)]
    pub parent: String,
    // lead collect 暂存的单个子任务结论：先记下、不立刻上报，等批量收齐再写一条 lead report。
    #[serde(default)]
    pub collect_staged: bool,
    #[serde(default)]
    pub collect_reported: bool,
    #[serde(default)]
    pub collect_tag: String,
    #[serde(default)]
    pub collect_note: String,
}

impl Claim {
    // 是否还占着任务（阶段=进行中/待回复）。占着的任务不能被别人重复领。
    pub fn active(&self) -> bool {
        matches!(self.stage_to.as_str(), STAGE_DOING | STAGE_WAIT)
    }

    // 是否正在执行（只有进行中参与心跳超时判定）。
    pub fn running(&self) -> bool {
        self.stage_to == STAGE_DOING
    }

    // 是否已收尾（已解决/已完成）。
    pub fn ended(&self) -> bool {
        matches!(self.stage_to.as_str(), STAGE_DONE | STAGE_CLOSED)
    }

    // 心跳时间。旧台账没有这个字段，退回 updated_at / created_at。
    pub fn heartbeat(&self) -> &str {
        if !self.heartbeat_at.is_empty() {
            &self.heartbeat_at
        } else if !self.updated_at.is_empty() {
            &self.updated_at
        } else {
            &self.created_at
        }
    }
}

#[derive(Clone)]
pub struct Store {
    pub root: PathBuf,
}

// 共享记忆目录的写锁持有者。同样是 OS 文件锁，Drop 或进程退出时自动释放。
pub struct MemoryLock {
    file: std::fs::File,
}

impl Drop for MemoryLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn now() -> String {
    chrono::Local::now().to_rfc3339()
}

// 距今多少秒。解析失败返回 0（当作刚发生），宁可晚回收也不误判回滚。
pub fn age_secs(ts: &str) -> i64 {
    if ts.is_empty() {
        return 0;
    }
    match chrono::DateTime::parse_from_rfc3339(ts) {
        Ok(t) => {
            let then = t.with_timezone(&chrono::Utc);
            chrono::Utc::now().signed_duration_since(then).num_seconds()
        }
        Err(_) => 0,
    }
}

impl Store {
    pub fn new() -> Store {
        Store {
            root: crate::config::data_dir(),
        }
    }

    pub fn ensure_dirs(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.root).map_err(|e| format!("创建数据目录失败: {e}"))?;
        std::fs::create_dir_all(self.root.join("projects"))
            .map_err(|e| format!("创建项目目录失败: {e}"))?;
        Ok(())
    }

    // ---- config ----
    pub fn load_config(&self) -> Config {
        Config::load(&self.root)
    }

    pub fn save_config(&self, cfg: &Config) -> Result<(), String> {
        self.ensure_dirs()?;
        cfg.save(&self.root)
    }

    // ---- switches ----
    pub fn switches_path(&self) -> PathBuf {
        self.root.join("switches.toml")
    }

    pub fn load_switches(&self) -> Switches {
        let path = self.switches_path();
        match std::fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).unwrap_or_default(),
            Err(_) => Switches::new(),
        }
    }

    pub fn save_switches(&self, sw: &Switches) -> Result<(), String> {
        self.ensure_dirs()?;
        let s = toml::to_string_pretty(sw).map_err(|e| e.to_string())?;
        std::fs::write(self.switches_path(), s).map_err(|e| e.to_string())
    }

    pub fn set_switch(&self, project_id: &str, skill: &str, on: bool) -> Result<(), String> {
        let mut sw = self.load_switches();
        sw.entry(project_id.to_string())
            .or_default()
            .insert(skill.to_string(), on);
        self.save_switches(&sw)
    }

    // ---- claims ledger ----
    pub fn claims_path(&self) -> PathBuf {
        self.root.join("claims.jsonl")
    }

    pub fn load_claims(&self) -> Vec<Claim> {
        let path = self.claims_path();
        let mut out = Vec::new();
        if let Ok(s) = std::fs::read_to_string(&path) {
            for line in s.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                // 旧台账的 state 字段只读兼容：映射到 Teambition 阶段名后就不必再存。
                // 这样历史 reverted/released/failed 不会因 stage_to 还停在「进行中」被误判为活动。
                let legacy = serde_json::from_str::<serde_json::Value>(line)
                    .ok()
                    .and_then(|v| v.get("state").and_then(|s| s.as_str()).map(str::to_string));
                if let Ok(mut c) = serde_json::from_str::<Claim>(line) {
                    if let Some(st) = legacy {
                        let stage = match st.as_str() {
                            "done" => STAGE_DONE,
                            "closed" => STAGE_CLOSED,
                            "reverted" | "released" | "failed" => STAGE_TODO,
                            "waiting" => STAGE_WAIT,
                            "running" | "claimed" => STAGE_DOING,
                            _ => "",
                        };
                        if !stage.is_empty() {
                            c.stage_to = stage.to_string();
                        }
                    }
                    out.push(c);
                }
            }
        }
        out
    }

    pub fn append_claim(&self, c: &Claim) -> Result<(), String> {
        self.ensure_dirs()?;
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.claims_path())
            .map_err(|e| e.to_string())?;
        let line = serde_json::to_string(c).map_err(|e| e.to_string())?;
        writeln!(f, "{}", line).map_err(|e| e.to_string())
    }

    pub fn save_claims(&self, claims: &[Claim]) -> Result<(), String> {
        self.ensure_dirs()?;
        let mut s = String::new();
        for c in claims {
            s.push_str(&serde_json::to_string(c).map_err(|e| e.to_string())?);
            s.push('\n');
        }
        std::fs::write(self.claims_path(), s).map_err(|e| e.to_string())
    }

    // 把本地台账的阶段名同步到 Teambition 实际阶段；note 非空则一并覆盖备注。
    pub fn set_claim_stage(
        &self,
        claim_id: &str,
        stage: &str,
        note: &str,
    ) -> Result<(), String> {
        self.patch_claim(claim_id, |c| {
            c.stage_to = stage.to_string();
            if !note.is_empty() {
                c.note = note.to_string();
            }
        })
    }

    // 按闭包改一条 claim。所有「改状态 / 续命 / 记提问」都走这里，
    // 避免每次加字段都复制一遍 load-modify-save。
    pub fn patch_claim<F>(&self, claim_id: &str, mut f: F) -> Result<(), String>
    where
        F: FnMut(&mut Claim),
    {
        let mut claims = self.load_claims();
        let mut found = false;
        for c in claims.iter_mut() {
            if c.claim_id == claim_id {
                f(c);
                c.updated_at = now();
                found = true;
            }
        }
        if !found {
            return Err(format!("找不到 claim: {claim_id}"));
        }
        self.save_claims(&claims)
    }

    // 续命：只刷新心跳，不动状态。返回刷新后的 claim。
    pub fn beat_claim(&self, claim_id: &str) -> Result<Claim, String> {
        let ts = now();
        self.patch_claim(claim_id, |c| c.heartbeat_at = ts.clone())?;
        self.load_claims()
            .into_iter()
            .find(|c| c.claim_id == claim_id)
            .ok_or_else(|| format!("找不到 claim: {claim_id}"))
    }

    // 批量续命：把某个会话占着的所有 running 任务心跳刷一遍。
    //
    // 任何 tb 命令启动时都会顺带调它（见 cmds::run），这样长构建期间
    // 只要中途跑过一次 tb，就不会被当成僵尸会话回收。
    pub fn beat_agent(&self, agent: &str) -> usize {
        let ts = now();
        let mut claims = self.load_claims();
        let mut n = 0;
        for c in claims.iter_mut() {
            if c.agent == agent && c.running() {
                c.heartbeat_at = ts.clone();
                c.updated_at = ts.clone();
                n += 1;
            }
        }
        if n > 0 {
            let _ = self.save_claims(&claims);
        }
        n
    }

    pub fn get_claim(&self, claim_id: &str) -> Option<Claim> {
        self.load_claims()
            .into_iter()
            .find(|c| c.claim_id == claim_id)
    }

    // 占着任务的活动 claim（running 或 waiting）。用于防重复领取。
    pub fn find_active_claim(&self, task_id: &str) -> Option<Claim> {
        self.load_claims()
            .into_iter()
            .find(|c| c.task_id == task_id && c.active())
    }

    // 当前所有活动 claim。sweep 和 status 用。
    pub fn active_claims(&self) -> Vec<Claim> {
        self.load_claims()
            .into_iter()
            .filter(|c| c.active())
            .collect()
    }

    // 能收用户回 1 的 claim：活动态 + 已解决。
    pub fn reply_eligible_claims(&self) -> Vec<Claim> {
        self.load_claims()
            .into_iter()
            .filter(|c| c.active() || c.stage_to == STAGE_DONE)
            .collect()
    }

    // ---- 会话存活标记 ----
    //
    // tb serve（MCP 常驻进程）每 30 秒写一次自己的心跳文件，进程被杀就停写。
    // 用独立文件而不是改 claims.jsonl，是为了避开「心跳线程回写把状态改回去」
    // 的竞态：两个写者碰同一个文件，后写的会把先写的状态覆盖掉。
    pub fn sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    pub fn touch_session(&self, tag: &str) -> Result<(), String> {
        std::fs::create_dir_all(self.sessions_dir()).map_err(|e| e.to_string())?;
        std::fs::write(self.sessions_dir().join(format!("{tag}.hb")), now())
            .map_err(|e| e.to_string())
    }

    // 会话心跳距今多少秒。没有心跳文件返回 None（= 这个会话从没跑过 serve）。
    pub fn session_age(&self, tag: &str) -> Option<i64> {
        let p = self.sessions_dir().join(format!("{tag}.hb"));
        let s = std::fs::read_to_string(p).ok()?;
        Some(age_secs(s.trim()))
    }

    pub fn drop_session(&self, tag: &str) {
        let _ = std::fs::remove_file(self.sessions_dir().join(format!("{tag}.hb")));
    }

    // ---- 等待心跳（判断「有人正在等回复」）----
    //
    // ask / wait 阻塞期间每轮写一次这个文件，进程被 kill（或者 agent 把命令丢进
    // 后台、会话结束后被清理）就停止刷新。据此判断「任务在等，但没人接了」。
    //
    // 为什么不复用 claims.jsonl 里的 heartbeat_at：
    //   那个是「会话活着」的信号（agent 在干活也会刷新）；
    //   这个是「有人正阻塞在等回复」的信号。两者生命周期不同，混用会互相误判。
    pub fn waits_dir(&self) -> PathBuf {
        self.root.join("waits")
    }

    // 记一次「我在等」。文件名只用 task_id，不做旧 clm/claim_id 兼容。
    // 内容两行：pid + 时间戳（pid 只用于排查，不参与判定）。
    pub fn wait_touch(&self, task_id: &str) {
        let d = self.waits_dir();
        let _ = std::fs::create_dir_all(&d);
        let _ = std::fs::write(
            d.join(format!("{task_id}.wait")),
            format!("{}\n{}", std::process::id(), now()),
        );
    }

    pub fn wait_drop(&self, task_id: &str) {
        let _ = std::fs::remove_file(self.waits_dir().join(format!("{task_id}.wait")));
    }

    // 距上次刷新多少秒。None = 文件不存在（从没等过，或已被清理）。
    pub fn wait_age(&self, task_id: &str) -> Option<i64> {
        let s = std::fs::read_to_string(self.waits_dir().join(format!("{task_id}.wait"))).ok()?;
        let ts = s.lines().nth(1)?.trim().to_string();
        Some(age_secs(&ts))
    }

    // ---- shared project memory ----
    pub fn project_dir(&self, project_id: &str) -> PathBuf {
        self.root.join("projects").join(project_id)
    }

    // ---- 通用能力：项目级「不用」名单 ----
    //
    // 全局开关在 data/caps.toml（这台机器有没有这条能力）；这里存的是
    // 「这个项目不用哪几条」——比如截图能力对纯文档项目没意义。
    // 单独一个文件，不塞进 switches.toml：那个文件是 skill 开关（默认关），
    // 语义相反（能力默认开），混一起迟早把默认值搞错。
    pub fn cap_off_path(&self, project_id: &str) -> PathBuf {
        self.project_dir(project_id).join("caps-off.toml")
    }

    pub fn load_cap_off(&self, project_id: &str) -> Vec<String> {
        #[derive(serde::Deserialize, Default)]
        struct F {
            #[serde(default)]
            off: Vec<String>,
        }
        match std::fs::read_to_string(self.cap_off_path(project_id)) {
            Ok(s) => toml::from_str::<F>(&s).unwrap_or_default().off,
            Err(_) => Vec::new(),
        }
    }

    /// on=false 表示「这个项目不用这条能力」。文件只记不用的，省得每次
    /// 新增能力还要回头给所有项目补一条。
    pub fn set_cap_off(&self, project_id: &str, name: &str, off: bool) -> Result<(), String> {
        let mut list = self.load_cap_off(project_id);
        list.retain(|n| n != name);
        if off {
            list.push(name.to_string());
        }
        list.sort();
        let p = self.cap_off_path(project_id);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("建目录失败: {e}"))?;
        }
        if list.is_empty() {
            let _ = std::fs::remove_file(&p);
            return Ok(());
        }
        let body = format!(
            "# 这个项目不用的通用能力（GUI「通用 skill」里取消勾选即写入）
off = [{}]
",
            list.iter()
                .map(|n| format!("\"{n}\""))
                .collect::<Vec<_>>()
                .join(", ")
        );
        std::fs::write(&p, body).map_err(|e| format!("写 {} 失败: {e}", p.display()))
    }

    // ---- tb 共享记忆开关（项目级，独立文件）----
    //
    // 读失败/文件不存在一律返回默认（enabled=false），不让开关文件损坏把命令卡死。
    pub fn load_tb_memory(&self, project_id: &str) -> TbMemory {
        let path = self.project_dir(project_id).join("tb-memory.toml");
        match std::fs::read_to_string(&path) {
            Ok(s) => toml::from_str(&s).unwrap_or_default(),
            Err(_) => TbMemory::default(),
        }
    }

    // 写开关：先写临时文件再 rename，读的一方只会看到完整旧版或完整新版。
    pub fn save_tb_memory(&self, project_id: &str, m: &TbMemory) -> Result<(), String> {
        let dir = self.project_dir(project_id);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let s = toml::to_string_pretty(m).map_err(|e| e.to_string())?;
        let path = dir.join("tb-memory.toml");
        let tmp = dir.join(".tb-memory.toml.tmp");
        std::fs::write(&tmp, s).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("保存 tb-memory.toml 失败: {e}")
        })
    }

    pub fn memory_dir(&self, project_id: &str) -> PathBuf {
        self.root.join("projects").join(project_id).join("memory")
    }

    // skill / mem 的本地导出目录：data/projects/<id>/skillmem/
    // 里面就两个文件（skill.md / mem.md），每次导出整份重写。
    pub fn skillmem_dir(&self, project_id: &str) -> PathBuf {
        self.project_dir(project_id).join("skillmem")
    }

    pub fn write_memory(
        &self,
        project_id: &str,
        file: Option<&str>,
        content: &str,
    ) -> Result<PathBuf, String> {
        let dir = self.memory_dir(project_id);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let name = file.unwrap_or("notes.md");
        let path = dir.join(name);
        let _lock = self.lock_memory(project_id)?;
        // 先写临时文件再 rename：读的一方只会看到「旧的完整版」或「新的完整版」，
        // 不会读到写了一半的内容。直接 fs::write 覆盖时并发读会读到截断文件。
        let tmp = dir.join(format!(".{name}.tmp"));
        std::fs::write(&tmp, content).map_err(|e| e.to_string())?;
        // Windows 上 rename 撞到「别人正打开目标文件」会报共享冲突，
        // 重试几次就过去了（读方只开着文件几毫秒）。
        let mut last = String::new();
        for _ in 0..10 {
            match std::fs::rename(&tmp, &path) {
                Ok(()) => return Ok(path),
                Err(e) => {
                    last = e.to_string();
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
        let _ = std::fs::remove_file(&tmp);
        Err(format!("替换 {name} 失败（可能被别的程序占着）: {last}"))
    }

    pub fn append_memory(&self, project_id: &str, content: &str) -> Result<PathBuf, String> {
        let dir = self.memory_dir(project_id);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join("notes.md");
        let _lock = self.lock_memory(project_id)?;
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        // **先拼成一个字符串，再单次 write_all**。
        // 以前直接 `writeln!(f, "...")`：格式化会把字面量和参数拆成 5 次 write，
        // 两个 agent 同时追加时中间就能插进别人的内容，记录会交错成乱码。
        let block = format!("\n## {stamp}\n{content}\n");
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        f.write_all(block.as_bytes()).map_err(|e| e.to_string())?;
        f.flush().map_err(|e| e.to_string())?;
        Ok(path)
    }

    // 共享记忆目录的写锁。
    //
    // 记忆目录是**按项目**共享的（所有任务、所有 agent 都写同一份 notes.md），
    // 所以并发写入必须串行。跟台账锁同一个思路：OS 文件锁，进程崩溃自动释放，
    // 不会留僵尸锁把后续所有命令卡死。
    fn lock_memory(&self, project_id: &str) -> Result<MemoryLock, String> {
        let dir = self.memory_dir(project_id);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        self.lock_path(&dir.join(".write.lock"), "共享记忆目录写锁")
    }

    // 项目级写锁：projects/<id>/<name>。
    //
    // 用途之一：两个 agent 同时发现「项目没有记忆任务」→ 各建一条。
    // 把「查→建」整段包进这把锁，同机就不会重复建（跨机仍可能，靠多条告警兜底）。
    #[allow(dead_code)] // 保留：通用项目级文件锁，未来并发场景要用
    pub fn lock_project(&self, project_id: &str, name: &str) -> Result<MemoryLock, String> {
        let dir = self.project_dir(project_id);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        self.lock_path(&dir.join(name), "项目写锁")
    }

    // 跟 lock_path 同一把 OS 文件锁，但抢不到立即返回 Err，不重试不 sleep。
    // 用途：单例锁（如 tba sub 常驻监听）第二个实例要秒退，不能等 10 秒。
    pub fn try_lock_path(&self, path: &std::path::Path, label: &str) -> Result<MemoryLock, String> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)
            .map_err(|e| format!("打开{label}失败: {e}"))?;
        file.try_lock()
            .map_err(|_| format!("另一个 tb 进程正占着{label}"))?;
        Ok(MemoryLock { file })
    }

    pub fn lock_path(&self, path: &std::path::Path, label: &str) -> Result<MemoryLock, String> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)
            .map_err(|e| format!("打开{label}失败: {e}"))?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(MemoryLock { file }),
                Err(_) => {
                    if std::time::Instant::now() >= deadline {
                        return Err(format!(
                            "另一个 tb 进程正占着{label}（等了 10 秒），稍后重试"
                        ));
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
        }
    }

    pub fn read_memory(&self, project_id: &str) -> Vec<(String, String)> {
        let dir = self.memory_dir(project_id);
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let mut entries: Vec<_> = rd.flatten().collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let p = e.path();
                if p.is_file() {
                    let name = p
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    // 跳过锁文件和临时文件：它们不是「记忆」，不该出现在 tb memory 里。
                    if name.starts_with('.') || name.ends_with(".tmp") {
                        continue;
                    }
                    if let Ok(s) = std::fs::read_to_string(&p) {
                        out.push((name, s));
                    }
                }
            }
        }
        out
    }

    // ---- mcp tools cache ----
    pub fn tools_cache_path(&self) -> PathBuf {
        self.root.join("tools-cache.json")
    }

    pub fn save_tools_cache(&self, tools: &[crate::tools::ToolInfo]) -> Result<(), String> {
        self.ensure_dirs()?;
        let s = serde_json::to_string_pretty(tools).map_err(|e| e.to_string())?;
        std::fs::write(self.tools_cache_path(), s).map_err(|e| e.to_string())
    }

    pub fn load_tools_cache(&self) -> Vec<crate::tools::ToolInfo> {
        let path = self.tools_cache_path();
        match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str::<Vec<crate::tools::ToolInfo>>(&s).unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    }

    // 项目信息的小缓存，供 UI 秒开。
    pub fn projects_cache_path(&self) -> PathBuf {
        self.root.join("projects-cache.json")
    }

    pub fn save_projects_cache(&self, list: &[(String, String)]) -> Result<(), String> {
        self.ensure_dirs()?;
        let s = serde_json::to_string_pretty(list).map_err(|e| e.to_string())?;
        std::fs::write(self.projects_cache_path(), s).map_err(|e| e.to_string())
    }

    pub fn load_projects_cache(&self) -> Vec<(String, String)> {
        let path = self.projects_cache_path();
        match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str::<Vec<(String, String)>>(&s).unwrap_or_default(),
            Err(_) => Vec::new(),
        }
    }

    // ---- 按 task_id 索引的合并状态（邮件水位 + 会话绑定）----
    //
    // Store.root 本身就是 data/ 目录（默认 C:\Users\user\tba\data），
    // 所以这里的落盘位置就是 data/task-state.json。
    pub fn task_state_path(&self) -> PathBuf {
        self.root.join("task-state.json")
    }

    pub fn load_task_states(&self) -> HashMap<String, TaskState> {
        match std::fs::read_to_string(self.task_state_path()) {
            Ok(s) => serde_json::from_str::<HashMap<String, TaskState>>(&s).unwrap_or_default(),
            Err(_) => HashMap::new(),
        }
    }

    pub fn save_task_states(&self, states: &HashMap<String, TaskState>) -> Result<(), String> {
        self.ensure_dirs()?;
        let s = serde_json::to_string_pretty(states).map_err(|e| e.to_string())?;
        let path = self.task_state_path();
        let tmp = self.root.join(".task-state.json.tmp");
        std::fs::write(&tmp, s).map_err(|e| e.to_string())?;
        // Windows 上目标文件被别的进程短暂打开时 rename 会失败，重试几次。
        let mut last = String::new();
        for _ in 0..10 {
            match std::fs::rename(&tmp, &path) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last = e.to_string();
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
        let _ = std::fs::remove_file(&tmp);
        Err(format!(
            "保存 task-state.json 失败（可能被别的程序占着）: {last}"
        ))
    }

    pub fn task_state(&self, task_id: &str) -> Option<TaskState> {
        self.load_task_states().remove(task_id)
    }

    pub fn update_task_state<F>(&self, task_id: &str, f: F) -> Result<(), String>
    where
        F: FnOnce(&mut TaskState),
    {
        if task_id.trim().is_empty() {
            return Err("task_id 不能为空".to_string());
        }
        let mut states = self.load_task_states();
        let state = states.entry(task_id.to_string()).or_default();
        f(state);
        self.save_task_states(&states)
    }

    // ---- ask_at / aN tag（按 task_id 键，与邮件水位同一份文件，原子写）----
    // 旧台账把它们放在 Claim.ask_at / Claim.note；现在统一收进 TaskState。
    pub fn ask_at(&self, task_id: &str) -> String {
        self.task_state(task_id)
            .map(|s| s.ask_at)
            .unwrap_or_default()
    }

    pub fn set_ask_at(&self, task_id: &str, ask_at: &str) -> Result<(), String> {
        self.update_task_state(task_id, |s| s.ask_at = ask_at.to_string())
    }

    pub fn clear_ask_at(&self, task_id: &str) -> Result<(), String> {
        self.set_ask_at(task_id, "")
    }

    pub fn agent_tag(&self, task_id: &str) -> String {
        self.task_state(task_id)
            .map(|s| s.tag)
            .unwrap_or_default()
    }

    pub fn set_agent_tag(&self, task_id: &str, tag: &str) -> Result<(), String> {
        self.update_task_state(task_id, |s| s.tag = tag.to_string())
    }

    // 同 tag 的活动任务 id，用于子代理派活去重。
    pub fn task_ids_by_tag(&self, tag: &str) -> Vec<String> {
        let tag = tag.trim();
        if tag.is_empty() {
            return Vec::new();
        }
        self.load_task_states()
            .into_iter()
            .filter(|(_, s)| s.tag.trim() == tag)
            .map(|(id, _)| id)
            .collect()
    }

    // ---- aN -> task_id 本地映射（不读 claim）----
    // 放 data/tag-map.json，与 data/briefs、data/lead-sessions 同目录。
    pub fn tag_map_path(&self) -> PathBuf {
        self.root.join("tag-map.json")
    }

    fn tag_map_archive_path(&self) -> PathBuf {
        self.root.join("tag-map.archive.json")
    }

    // tag-map 的键必须含 owner/lead session：两个会话可以各有一个 a1，
    // 绝不让裸 aN 的全局映射把旧 owner 带到新会话。
    pub fn tag_map_key(tag: &str, session_id: &str) -> String {
        let tag = tag.trim();
        let sid = crate::ops::normalize_session_id(session_id);
        format!("{tag}@{sid}")
    }

    pub fn tag_from_map_key(key: &str) -> &str {
        key.split_once('@').map(|(tag, _)| tag).unwrap_or(key)
    }

    pub fn tag_map_entries(&self) -> Vec<(String, TagBinding)> {
        self.load_tag_map()
            .into_iter()
            .map(|(key, b)| (Self::tag_from_map_key(&key).to_string(), b))
            .collect()
    }

    pub fn tag_binding_for_session(&self, tag: &str, session_id: &str) -> Option<TagBinding> {
        let tag = tag.trim();
        if tag.is_empty() || !crate::ops::is_agent_tag(tag) {
            return None;
        }
        let map = self.load_tag_map();
        let scoped = Self::tag_map_key(tag, session_id);
        if let Some(b) = map.get(&scoped) {
            return Some(b.clone());
        }
        // 无 owner 的旧映射可以读，但它绝不能携带旧 session_id。
        let global = Self::tag_map_key(tag, "");
        if scoped != global {
            if let Some(b) = map.get(&global) {
                if b.session_id.trim().is_empty() {
                    return Some(b.clone());
                }
            }
        }
        None
    }

    pub fn tag_binding_for_child_session(&self, tag: &str, child_sid: &str) -> Option<TagBinding> {
        let tag = tag.trim();
        let child = crate::ops::normalize_session_id(child_sid);
        if tag.is_empty() || child.is_empty() {
            return None;
        }
        self.tag_map_entries()
            .into_iter()
            .find(|(t, b)| t == tag && crate::ops::normalize_session_id(&b.child_session_id) == child)
            .map(|(_, b)| b)
    }

    pub fn tag_binding_for_task(&self, task_id: &str) -> Option<(String, TagBinding)> {
        let task_id = task_id.trim();
        if task_id.is_empty() {
            return None;
        }
        self.tag_map_entries()
            .into_iter()
            .find(|(_, b)| b.task_id == task_id)
    }

    // 旧版裸 aN 键按 binding 里的 owner 迁到会话隔离键；owner 为空落到 aN@。
    fn rekey_tag_map(map: &mut HashMap<String, TagBinding>) -> bool {
        let old = std::mem::take(map);
        let mut changed = false;
        for (key, b) in old {
            let tag = Self::tag_from_map_key(&key).to_string();
            let next = Self::tag_map_key(&tag, &b.session_id);
            if next != key {
                changed = true;
            }
            map.insert(next, b);
        }
        changed
    }

    fn load_tag_map_raw(&self) -> HashMap<String, TagBinding> {
        match std::fs::read_to_string(self.tag_map_path()) {
            Ok(s) => serde_json::from_str::<HashMap<String, TagBinding>>(&s).unwrap_or_default(),
            Err(_) => HashMap::new(),
        }
    }

    pub fn load_tag_map(&self) -> HashMap<String, TagBinding> {
        let mut map = self.load_tag_map_raw();
        let mut changed = self.migrate_legacy_tag_owners(&mut map);
        changed |= Self::rekey_tag_map(&mut map);
        if changed {
            let _ = self.save_tag_map(&map);
        }
        map
    }

    // 旧数据的 session_id 被 ask 覆盖成 child session；从 task-state.parent 指向的
    // lead claim 标题恢复 owner，并把被覆盖的 session 挪到 child_session_id。
    fn migrate_legacy_tag_owners(&self, map: &mut HashMap<String, TagBinding>) -> bool {
        let claims = self.load_claims();
        let mut changed = false;
        for b in map.values_mut() {
            if !b.child_session_id.is_empty() || b.task_id.trim().is_empty() {
                continue;
            }
            let Some(st) = self.task_state(&b.task_id) else { continue };
            let child = st.session.trim();
            if child.is_empty() {
                continue;
            }
            if crate::ops::normalize_session_id(&b.session_id)
                != crate::ops::normalize_session_id(child)
            {
                continue;
            }
            let parent = st.parent.trim();
            if parent.is_empty() {
                continue;
            }
            let owner = claims
                .iter()
                .find(|c| c.task_id == parent && c.task_name.starts_with("lead:"))
                .and_then(|c| c.task_name.strip_prefix("lead:"))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(crate::ops::normalize_session_id)
                .unwrap_or("");
            if owner.is_empty() {
                continue;
            }
            b.child_session_id = b.session_id.clone();
            b.session_id = owner.to_string();
            changed = true;
        }
        changed
    }

    pub fn save_tag_map(&self, map: &HashMap<String, TagBinding>) -> Result<(), String> {
        self.ensure_dirs()?;
        let s = serde_json::to_string_pretty(map).map_err(|e| e.to_string())?;
        let path = self.tag_map_path();
        let tmp = self.root.join(".tag-map.json.tmp");
        std::fs::write(&tmp, s).map_err(|e| e.to_string())?;
        let mut last = String::new();
        for _ in 0..10 {
            match std::fs::rename(&tmp, &path) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    last = e.to_string();
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
        let _ = std::fs::remove_file(&tmp);
        Err(format!("保存 tag-map.json 失败: {last}"))
    }

    // 建任务时落绑定：(tag, owner session) -> task_id / project_id。
    // 键按会话隔离；全局键只表示「无 owner」，绝不继承旧 owner。
    pub fn set_tag_binding(
        &self,
        tag: &str,
        task_id: &str,
        session_id: &str,
        project_id: &str,
    ) -> Result<(), String> {
        let tag = tag.trim();
        let task_id = task_id.trim();
        if tag.is_empty() || task_id.is_empty() {
            return Ok(());
        }
        let key = Self::tag_map_key(tag, session_id);
        let mut map = self.load_tag_map();
        let old = map.get(&key).cloned().unwrap_or_default();
        let child_session_id = if old.task_id == task_id { old.child_session_id } else { String::new() };
        map.insert(
            key,
            TagBinding {
                task_id: task_id.to_string(),
                session_id: session_id.trim().to_string(),
                child_session_id,
                project_id: if project_id.trim().is_empty() { old.project_id } else { project_id.trim().to_string() },
                created_at: if old.created_at.is_empty() { chrono::Local::now().to_rfc3339() } else { old.created_at },
            },
        );
        self.save_tag_map(&map)
    }

    // 兼容只读调用：按当前 DSH 会话查；绝不返回别的会话的 aN 绑定。
    pub fn tag_binding(&self, tag: &str) -> Option<TagBinding> {
        let sid = std::env::var("DSH_SESSION_ID").unwrap_or_default();
        self.tag_binding_for_session(tag, &sid)
    }

    // 子代理第一次 ask 时才拿得到自己的 session_id：只写 child_session_id，
    // 绝不覆盖 owner(session_id)，否则 next_agent_tag 会误判 aN 没用过。
    pub fn fill_tag_child_session(&self, task_id: &str, child_sid: &str) {
        let child_sid = child_sid.trim();
        if task_id.trim().is_empty() || child_sid.is_empty() {
            return;
        }
        let mut map = self.load_tag_map();
        let mut changed = false;
        for b in map.values_mut() {
            if b.task_id == task_id && b.child_session_id != child_sid {
                b.child_session_id = child_sid.to_string();
                changed = true;
            }
        }
        if changed {
            let _ = self.save_tag_map(&map);
        }
    }

    #[allow(dead_code)]
    #[deprecated(note = "use fill_tag_child_session; session_id is now owner/lead session")]
    pub fn fill_tag_binding_session(&self, task_id: &str, child_sid: &str) {
        self.fill_tag_child_session(task_id, child_sid);
    }

    fn load_tag_archive(&self) -> HashMap<String, ArchivedTagBinding> {
        match std::fs::read_to_string(self.tag_map_archive_path()) {
            Ok(s) => serde_json::from_str::<HashMap<String, ArchivedTagBinding>>(&s)
                .unwrap_or_default(),
            Err(_) => HashMap::new(),
        }
    }

    fn save_tag_archive(&self, map: &HashMap<String, ArchivedTagBinding>) -> Result<(), String> {
        self.ensure_dirs()?;
        let s = serde_json::to_string_pretty(map).map_err(|e| e.to_string())?;
        let path = self.tag_map_archive_path();
        let tmp = self.root.join(".tag-map.archive.json.tmp");
        std::fs::write(&tmp, s).map_err(|e| e.to_string())?;
        for _ in 0..10 {
            if std::fs::rename(&tmp, &path).is_ok() {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let _ = std::fs::remove_file(&tmp);
        Err("保存 tag-map.archive.json 失败".to_string())
    }

    fn tag_binding_is_active(&self, b: &TagBinding, claims: &[Claim]) -> bool {
        if claims.iter().any(|c| c.task_id == b.task_id && c.active()) {
            return true;
        }
        self.task_state(&b.task_id)
            .map(|s| {
                !s.session.is_empty()
                    || !s.ask_at.is_empty()
                    || s.collect_staged
                    || s.collect_reported
            })
            .unwrap_or(false)
    }

    // 新会话 bind 时按需归档清理：只删其它 owner 的旧绑定，活跃任务/仍活着的
    // 子会话/保留期内的记录一律不动。child_alive 由调用方提供（DSH 投影判活）。
    pub fn prune_tag_map<F>(
        &self,
        current_sid: &str,
        retention_days: i64,
        child_alive: F,
    ) -> Result<usize, String>
    where
        F: Fn(&str) -> bool,
    {
        let current = crate::ops::normalize_session_id(current_sid);
        if current.is_empty() {
            return Ok(0);
        }
        let min_age = retention_days.max(1).saturating_mul(86_400);
        let claims = self.load_claims();
        let mut map = self.load_tag_map();
        let mut archive = self.load_tag_archive();
        let mut removed = 0usize;

        for (key, b) in map.clone() {
            let tag = Self::tag_from_map_key(&key).to_string();
            if crate::ops::normalize_session_id(&b.session_id) == current {
                continue;
            }
            if age_secs(&b.created_at) < min_age {
                continue;
            }
            if self.tag_binding_is_active(&b, &claims) {
                continue;
            }
            if !b.child_session_id.is_empty() && child_alive(&b.child_session_id) {
                continue;
            }
            let archive_key = format!("{}@{}", tag, crate::ops::normalize_session_id(&b.session_id));
            archive.insert(
                archive_key,
                ArchivedTagBinding {
                    binding: b,
                    pruned_at: chrono::Local::now().to_rfc3339(),
                    reason: "owner-prune".to_string(),
                },
            );
            map.remove(&key);
            removed += 1;
        }
        if removed > 0 {
            self.save_tag_archive(&archive)?;
            self.save_tag_map(&map)?;
        }
        Ok(removed)
    }

    // 换 lead session 时整表清空：旧会话留下的水位/映射一律作废。
    pub fn clear_task_states(&self) -> Result<(), String> {
        self.save_task_states(&HashMap::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tba-task-state-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn task_states_roundtrip_and_clear() {
        let root = tmp("roundtrip");
        let store = Store { root: root.clone() };
        store
            .update_task_state("task-a", |s| {
                s.session = "sess-1".into();
                s.uid = 42;
                s.uidvalidity = 7;
            })
            .unwrap();
        store.update_task_state("task-b", |s| s.uid = 9).unwrap();

        assert_eq!(store.load_task_states().len(), 2);
        let a = store.task_state("task-a").unwrap();
        assert_eq!(a.session, "sess-1");
        assert_eq!(a.uid, 42);
        assert_eq!(a.uidvalidity, 7);
        assert_eq!(store.task_state("task-b").unwrap().uid, 9);
        assert!(store.task_state("task-missing").is_none());
        assert!(root.join("task-state.json").is_file());

        store.clear_task_states().unwrap();
        assert!(store.load_task_states().is_empty());
        assert!(store.task_state("task-a").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn broken_task_state_file_is_treated_as_empty() {
        let root = tmp("broken");
        std::fs::write(root.join("task-state.json"), "{ not json").unwrap();
        let store = Store { root: root.clone() };
        assert!(store.load_task_states().is_empty());
        assert!(store.task_state("task-a").is_none());

        store.update_task_state("task-a", |s| s.uid = 5).unwrap();
        assert_eq!(store.task_state("task-a").unwrap().uid, 5);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn task_state_defaults_for_missing_fields() {
        let root = tmp("defaults");
        std::fs::write(root.join("task-state.json"), r#"{"task-a":{}}"#).unwrap();
        let store = Store { root: root.clone() };
        let s = store.task_state("task-a").unwrap();
        assert_eq!(s.session, "");
        assert_eq!(s.uid, 0);
        assert_eq!(s.uidvalidity, 0);
        assert_eq!(s.ask_at, "");
        assert_eq!(s.tag, "");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ask_at_and_agent_tag_roundtrip_by_task_id() {
        let root = tmp("ask-tag");
        let store = Store { root: root.clone() };
        store.set_ask_at("t-1", "2026-01-01T00:00:00+08:00").unwrap();
        store.set_agent_tag("t-1", "agent-7").unwrap();
        store.set_agent_tag("t-2", "agent-7").unwrap();
        store.set_agent_tag("t-3", "agent-8").unwrap();

        assert_eq!(store.ask_at("t-1"), "2026-01-01T00:00:00+08:00");
        assert_eq!(store.ask_at("t-2"), "");
        assert_eq!(store.agent_tag("t-1"), "agent-7");
        assert_eq!(store.ask_at("t-missing"), "");

        let mut tagged = store.task_ids_by_tag("agent-7");
        tagged.sort();
        assert_eq!(tagged, vec!["t-1".to_string(), "t-2".to_string()]);

        store.clear_ask_at("t-1").unwrap();
        assert_eq!(store.ask_at("t-1"), "");
        // 清 ask_at 不能把同条目的 tag 或邮件水位冲掉。
        assert_eq!(store.agent_tag("t-1"), "agent-7");
        store.update_task_state("t-1", |s| s.uid = 42).unwrap();
        assert_eq!(store.task_state("t-1").unwrap().uid, 42);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tag_binding_survives_without_claims() {
        let root = tmp("tag-map-roundtrip");
        let store = Store { root: root.clone() };
        // 没有 claims.jsonl：aN 映射只靠 tag-map.json。
        assert!(!root.join("claims.jsonl").exists());
        store.set_tag_binding("a6", "task-a6", "", "p-1").unwrap();
        let b = store.tag_binding_for_session("a6", "").unwrap();
        assert_eq!(b.task_id, "task-a6");
        assert_eq!(b.project_id, "p-1");
        assert!(b.session_id.is_empty());
        assert!(b.child_session_id.is_empty());

        // 子代理首次 ask 只回填 child_session_id，owner 不动。
        store.fill_tag_child_session("task-a6", "session-child");
        let b = store.tag_binding_for_session("a6", "").unwrap();
        assert_eq!(b.session_id, "");
        assert_eq!(b.child_session_id, "session-child");
        assert_eq!(b.project_id, "p-1");

        // 同 task_id 覆盖写保留 child；换 task_id 则清空 child（新子代理还没 ask）。
        store.set_tag_binding("a6", "task-a6", "", "p-1").unwrap();
        assert_eq!(store.tag_binding_for_session("a6", "").unwrap().child_session_id, "session-child");
        store.set_tag_binding("a6", "task-a6-new", "", "p-1").unwrap();
        let b = store.tag_binding_for_session("a6", "").unwrap();
        assert_eq!(b.task_id, "task-a6-new");
        assert!(b.child_session_id.is_empty());
        assert!(store.tag_binding_for_session("a99", "").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn lead_claim(task_id: &str, title: &str) -> Claim {
        Claim {
            claim_id: format!("clm-{task_id}"),
            task_id: task_id.to_string(),
            task_name: title.to_string(),
            project_id: "p-test".to_string(),
            stage_from: STAGE_DOING.to_string(),
            stage_to: STAGE_DOING.to_string(),
            agent: "mcp".to_string(),
            cwd: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            note: String::new(),
            last_note: String::new(),
            heartbeat_at: String::new(),
            tasklist_from: String::new(),
            question: String::new(),
        }
    }

    #[test]
    fn migrate_legacy_tag_owner_from_parent_lead() {
        let root = tmp("tag-map-migrate");
        let store = Store { root: root.clone() };
        store.save_claims(&[lead_claim("lead-1", "lead: session-owner")]).unwrap();
        store.update_task_state("task-a2", |s| {
            s.session = "child-session".into();
            s.parent = "lead-1".into();
        }).unwrap();
        // 老格式：只有 session_id，且被 ask 覆盖成 child session。
        let raw = serde_json::json!({
            "a2": {
                "task_id": "task-a2",
                "session_id": "child-session",
                "project_id": "p-test",
                "created_at": "2026-01-01T00:00:00+08:00"
            }
        });
        std::fs::write(store.tag_map_path(), raw.to_string()).unwrap();

        let b = store.tag_binding_for_session("a2", "owner").unwrap(); // load 时 lazy 迁移
        assert_eq!(b.session_id, "owner");
        assert_eq!(b.child_session_id, "child-session");
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(store.tag_map_path()).unwrap()).unwrap();
        assert_eq!(saved["a2@owner"]["session_id"], "owner");
        assert_eq!(saved["a2@owner"]["child_session_id"], "child-session");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prune_tag_map_archives_stale_and_keeps_current_and_active() {
        let root = tmp("tag-map-prune");
        let store = Store { root: root.clone() };
        let old = "2026-01-01T00:00:00+08:00";
        store.set_tag_binding("a1", "task-current", "session-current", "p-test").unwrap();
        store.set_tag_binding("a2", "task-active", "session-old", "p-test").unwrap();
        store.set_tag_binding("a3", "task-stale", "session-old", "p-test").unwrap();
        store.set_tag_binding("a4", "task-child-alive", "session-old", "p-test").unwrap();
        for (tag, sid, created) in [
            ("a1", "session-current", old), ("a2", "session-old", old),
            ("a3", "session-old", old), ("a4", "session-old", old),
        ] {
            let mut map = store.load_tag_map_raw();
            let key = Store::tag_map_key(tag, sid);
            if let Some(b) = map.get_mut(&key) { b.created_at = created.to_string(); }
            store.save_tag_map(&map).unwrap();
        }
        store.save_claims(&[lead_claim("active-claim", "a2: active")]).unwrap();
        let mut claims = store.load_claims();
        claims[0].task_id = "task-active".to_string();
        claims[0].task_name = "a2: active".to_string();
        store.save_claims(&claims).unwrap();
        store.update_task_state("task-child-alive", |s| s.session = "child-alive".into()).unwrap();
        store.fill_tag_child_session("task-child-alive", "child-alive");

        let removed = store.prune_tag_map("session-current", 7, |sid| sid == "child-alive").unwrap();
        assert_eq!(removed, 1, "只归档 a3：当前 owner、活动任务、活着的子会话都保留");
        assert!(store.tag_binding_for_session("a1", "session-current").is_some());
        assert!(store.tag_binding_for_session("a2", "session-old").is_some());
        assert!(store.tag_binding_for_session("a4", "session-old").is_some());
        assert!(store.tag_binding_for_session("a3", "session-old").is_none());
        let archive = store.load_tag_archive();
        assert!(archive.keys().any(|k| k.starts_with("a3@")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
