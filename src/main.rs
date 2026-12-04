use clap::{Parser, Subcommand};

mod aggregator;
mod caps;
mod collect;
mod cmds;
mod config;
mod create;
mod events;
mod git;
mod gitbutler;
mod magpie_switch;
mod mail;
mod mcp_server;
mod mortis_binding;
mod mortis_ws;
mod naming;
mod oauth;
mod ops;
mod preset_install;
mod proc;
mod shot;
mod store;
mod tb;
mod toolchain;
mod tools;
mod ui;

#[derive(Parser)]
#[command(
    name = "tba",
    version,
    about = "TBA - Teambition Agent (CLI + MCP + 窗口)"
)]
pub struct Cli {
    // 子命令可选：不带参数直接跑 = 打开 GUI（双击 tb / 直接 tb 即窗口）。
    // agent 调用一律用显式子命令走 CLI。
    #[command(subcommand)]
    pub cmd: Option<Cmd>,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// 登录。tb login --token <令牌>，或配置 OAuth 后 tb login
    Login {
        #[arg(long)]
        token: Option<String>,
    },
    /// 退出登录
    Logout,
    /// 查看/切换本地配置。切换服务地址不会动 token
    Config {
        /// 显示当前配置(token 打码)
        #[arg(long)]
        show: bool,
        /// 切换 MCP 服务地址。已登录的 token 会保留
        #[arg(long)]
        url: Option<String>,
        /// 文案里的工具路径（可指向短路径的目录联接，省 token）。传空串清除
        #[arg(long)]
        tool: Option<String>,
        /// `tba mortis` 调用的 mortis-up.ps1 路径（legacy，现已不用）。传空串清除
        #[arg(long)]
        mortis_script: Option<String>,
        /// koishi-mortis 仓库根目录（bridge / tba sub 的 cwd）。传空串清除
        #[arg(long)]
        mortis_repo: Option<String>,
        /// node.exe 路径。留空则自动探测（Program Files 优先，PATH 兜底）。传空串清除
        #[arg(long)]
        mortis_node: Option<String>,
        /// agent-map 建议新会话基于的模型价格指标（hy4flash/dsflash/gpt-sol/gpt-astra/gpt-luna/claude-sonnet/claude-opus/claude-haiku）。传空串恢复默认 hy4flash
        #[arg(long)]
        advice_model: Option<String>,
    },
    /// GitButler CLI 绑定：status 看状态 / install 装到运行目录 / path 打印路径。
    /// 优先级高于 Teambition：缺它 TBHub 不干活
    #[command(name = "gitbutler")]
    GitButler {
        /// status | install | path | set | clear
        #[arg(default_value = "status")]
        action: String,
        /// set 用：but.exe 路径，或它所在的目录
        #[arg(long)]
        path: Option<String>,
    },
    /// 列出企业下所有项目
    Projects,
    /// 确保项目有 7 个工作流状态: 未完成/进行中/待回复/已解决/已完成 + skill/mem。缺的自动补
    Init {
        #[arg(long)]
        project: String,
    },
    /// 刷新当前工作区的 AGENTS.md：用 tba 生成器重生成自动块（bootstrap/entry/rules/ultracave），
    /// 用户手写内容一字不动；--f 则整份用最新 AGENTS.md 覆盖
    Refresh {
        /// 强制整份覆盖（含用户手写内容）。默认只重写 tba 自动生成的块
        #[arg(long)]
        f: bool,
    },
    /// 给当前目录接一个 Teambition 项目：有就复用，没有就新建，并补齐阶段/记忆状态。
    /// 幂等，可反复跑。成功后把 project id 记到 .tba/project
    EnsureProject {
        /// 项目名。给了但项目不存在就新建
        #[arg(long)]
        name: Option<String>,
        /// 已有项目 id（跳过按名字查找）
        #[arg(long)]
        project: Option<String>,
        /// 只扫目录列出候选项目名（含来源、是否已有同名），不创建、不写绑定。
        /// 给人拍板用：先看候选，再决定 --name 填什么
        #[arg(long)]
        dry_run: bool,
        /// 确实要用当前目录名当项目名（不给 --name / --project 时必须显式加这个）
        #[arg(long)]
        yes: bool,
    },
    /// 接入项目：扫目录列候选名 -> 你拍板 -> 建/复用项目 -> 补 7 状态 ->
    /// 写 .tba/project -> 补 AGENTS.md 入口 -> 打印开工文案。一条命令跑完初始化文案
    Create {
        /// 项目名。给了就直接用，跳过交互拍板
        #[arg(long)]
        name: Option<String>,
        /// 目标目录。缺省当前目录；窗口里可以选任意目录
        #[arg(long)]
        dir: Option<String>,
        /// 已有项目 id：同名多个时指定复用哪个
        #[arg(long)]
        project: Option<String>,
        /// 只列候选，不建项目、不写文件
        #[arg(long)]
        dry: bool,
        /// 建完顺手：写 MCP 配置 + 当场领一条任务（陌生 agent 自举用）
        #[arg(long)]
        go: bool,
    },
    /// 列出项目的所有 skill 及本地开关
    Skills {
        #[arg(long)]
        project: String,
    },
    /// 打印单个 skill 的完整内容。文案里只列 skill 名字，agent 用到哪个读哪个（省 token）
    Skill {
        /// skill 名字（和 tb skills 列出的一致）
        name: String,
        #[arg(long)]
        project: String,
    },
    /// 把本地文件推成一条 skill（任务类型=skill）。同名则更新内容
    SkillPush {
        #[arg(long)]
        project: String,
        #[arg(long)]
        file: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// 把内置 skill 模板推到项目里（shot / git-main / release / gui-notes）。同名覆盖
    SkillInit {
        #[arg(long)]
        project: String,
        /// 只推某一个。不给就推全部
        #[arg(long)]
        name: Option<String>,
    },
    /// 把项目 skill / mem 拉成本地两个 md：data/projects/<id>/skillmem/{skill,mem}.md
    SkillMem {
        #[arg(long)]
        project: String,
        /// 导出后直接打开文件夹
        #[arg(long)]
        open: bool,
    },
    /// 打开/关闭本地 skill 开关。开关只存本地
    Switch {
        #[arg(long)]
        project: String,
        #[arg(long)]
        skill: String,
        #[arg(long)]
        on: bool,
        #[arg(long)]
        off: bool,
    },
    /// 内部命令：把 lead 主会话回复镜像到 lead task 的「待回复」字段。
    #[command(name = "lead-mirror", hide = true)]
    LeadMirror {
        #[arg(long)]
        session_id: String,
        #[arg(long)]
        file: String,
    },
    /// 内部命令：bridge 把本轮会话用量写到 lead task 备注最后一行。
    #[command(name = "lead-usage", hide = true)]
    LeadUsage {
        #[arg(long)]
        session_id: String,
        #[arg(long)]
        content: String,
        #[arg(long)]
        usage: String,
    },
    /// 按阶段列出任务
    Tasks {
        #[arg(long)]
        project: String,
        #[arg(long)]
        stage: Option<String>,
    },
    /// 查一条任务现在到底在哪：工作流状态 + 看板列 + 是否完成
    Show {
        /// 任务链接 https://www.teambition.com/task/<id> 或裸任务 id
        target: String,
    },
    /// 【已废弃】改用 `tba sub` 常驻监听；派活走 `tba_dispatch({tag,title,brief})`。
    #[command(hide = true, visible_aliases = ["g", "r", "run"])]
    Go {
        /// 项目 id。省略则按 .tba/project 绑定解析
        #[arg(long)]
        project: Option<String>,
        /// 当前工作区还没接 Teambition 项目时，用这个名字建项目 + 初始化 + 写绑定 + 补 AGENTS.md。
        /// 没给名字时 tba 会打印候选名让你选，选好后重跑 `tba go --name "<名字>"`。
        #[arg(long)]
        name: Option<String>,
        /// 不自动往当前目录补 AGENTS.md 入口
        #[arg(long)]
        no_entry: bool,
        /// 直连模式：不领任务、不碰 Teambition，直接在当前对话框里交互
        #[arg(long)]
        off: bool,
        /// 任务文字。两种用法：
        /// 1) 跟 --off：直连模式，这段文字就是本次任务（不领任务、不碰 Teambition）。
        ///    例：tba go -off 把侧栏改窄一点
        /// 2) 不跟 --off：在 Teambition 新建一条任务，标题=这段文字，置「进行中」+ 看板列「进行中」。
        ///    例：tba go 把侧栏改窄一点
        #[arg(num_args = 0.., value_name = "TASK")]
        task: Vec<String>,
    },
    /// 内部命令：bridge 在 DSH 会话重绑时更新 leadN.session。
    #[command(name = "session")]
    SessionSet {
        /// 动作：set
        action: String,
        /// 工作区目录
        cwd: String,
        /// 新的 DSH 会话 ID
        session_id: String,
    },
    /// 任务中枢：裸 `tba sub` 常驻监听本项目所有「未完成」状态 task（排除子任务）。
    /// 启动时绑定 lead 任务、把不在「未完成」列的未完成任务归位，并把「已解决」任务收进「已完成」列。
    /// 用户回数字 9 时，sink 汇总所有未完成任务转「进行中」并一次性发给 lead。
    /// lead 用 `tba_dispatch({tag,title,brief})` 派活，完成用 `tba task complete <task_id>`。
    /// Run tba agent-map before dispatch; assign by advice & sub-agent relevance.
    /// 监听不退出，用 serve_start() 挂后台；给 target 派已有任务 / 跟文字建任务仍是单次动作。
    #[command(visible_aliases = ["sub", "sg"])]
    Subagent {
        /// 派子代理时：任务链接 https://www.teambition.com/task/<id> 或裸 task_id。
        /// 给了就派这条已存在的任务；不给就走裸命令常驻监听。
        /// 跟了后面的文字（建任务模式）时本字段忽略。
        target: Option<String>,
        /// 派子代理的项目 id，或建任务时指定项目 id（默认按 .tba/project 绑定解析）。
        #[arg(long)]
        project: Option<String>,
        /// 当前工作区还没接 Teambition 项目时，用这个名字建项目 + 初始化 + 写绑定 + 补 AGENTS.md。
        /// 没给名字时 tba 会打印候选名让你选，选好后重跑 `tba sub --name "<名字>"`。
        #[arg(long)]
        name: Option<String>,
        /// 子代理标记（字面 aN，如 a2；新子代理可省略，由 tba 自动递增分配）。
        /// 派活走 `tba_dispatch({tag,title,brief})`（tag 用 aN，续派复用原 tag）；bridge 自动激活 subagent。
        #[arg(long, visible_alias = "tag")]
        agent_tag: Option<String>,
        /// 随 tba sub 常驻监听启动 mortis WS sink 数据源（仅 `tba sub mortis` 默认开；也可显式 --mortis-ws）。
        #[arg(long)]
        mortis_ws: bool,
        /// 关闭 mortis WS sink 数据源。
        #[arg(long)]
        no_mortis_ws: bool,
        /// 把当前会话绑定到 mortis-memory 的 leadN（数字）。
        #[arg(long, value_name = "N")]
        lead: Option<u32>,
        /// 指定工作区目录：切过去后再解析 .tba/project 绑定（配合 ##N new --path）。
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
        /// 新建一条任务并置「进行中」+ 看板列「进行中」：标题即后面的文字（多词直接写，不用引号）。
        /// 例：tba sub 把侧栏改窄一点
        /// 给了文字就走「建任务」分支，不再派子代理、不再领任务。
        #[arg(num_args = 0.., value_name = "TASK")]
        task: Vec<String>,
    },
    /// 接单：给任务链接或 id，改成「进行中」并挪到看板列「进行中」
    Take {
        /// 任务链接 https://www.teambition.com/task/<id> 或裸任务 id
        target: String,
        /// 记录是谁接的（多 agent 时用来区分）
        #[arg(long)]
        agent: Option<String>,
    },
    /// 【已废弃】派活走 `tba_dispatch({tag,title,brief})`。
    #[command(hide = true)]
    Start {
        /// 项目 id。省略则按 .tba/project 绑定解析
        #[arg(long)]
        project: Option<String>,
        /// 任务标题。留空则从 --file 的 `# 标题` 行或文件名推断
        #[arg(long)]
        title: Option<String>,
        /// 任务正文（短文本）
        #[arg(long)]
        note: Option<String>,
        /// 任务正文文件（markdown）。和 --note 二选一，同时给以 --note 为准
        #[arg(long)]
        file: Option<String>,
        /// 记录是谁开工的
        #[arg(long)]
        agent: Option<String>,
    },
    /// 任务管理：new 建任务 / list 列未完成任务 / complete 完成任务（终态「已完成」）。
    /// 派活走 `tba_dispatch({tag,title,brief})`；对外只用 Teambition task_id，tag 用字面 aN（a1/a2/...）。
    Task {
        /// new | list | complete（默认 list；sub 是兼容别名，派活不要再用命令行，走 tba_dispatch）
        #[arg(default_value = "list")]
        action: String,
        /// 项目 id。省略则按 .tba/project 绑定解析
        #[arg(long)]
        project: Option<String>,
        /// new 用：子代理标记，字面 aN（如 a1/a2/...）
        #[arg(long)]
        tag: Option<String>,
        /// new 用：任务标题（可省，缺省从 --text 首行取；简报才是必填）
        #[arg(long)]
        title: Option<String>,
        /// new 用：任务正文（短文本）
        #[arg(long)]
        text: Option<String>,
        /// 指定工作区目录：切过去后再解析 .tba/project 绑定（配合 ##N new --path）。
        #[arg(long, value_name = "PATH")]
        path: Option<String>,
        /// complete 用：Teambition task_id（或任务链接）
        target: Option<String>,
    },
    /// 提问：普通 -q 改成「待回复」+ 看板列「待回复」；--done 改成「已解决」+ 看板列「已解决」。
    /// 问题写进任务备注并发邮件，回复监听由 tba serve 聚合器托管。
    Ask {
        /// task_id 或子代理 tag aN（省略时从当前会话解析：lead→本会话 lead task，子代理→自己的 task）
        #[arg(value_name = "task_id|aN")]
        claim_id: Option<String>,
        /// 要问用户的话
        #[arg(long, short = 'q')]
        question: Option<String>,
        /// 用标准的「已解决，请确认」三选项：任务转「已解决」，用户回 1 再升级为「已完成」
        #[arg(long)]
        done: bool,
        /// 只问不挂监听。红线禁止使用：没人接回复，任务会一直卡在「待回复」
        #[arg(long)]
        no_wait: bool,
        /// 直连模式：不写任务、不发邮件、不阻塞，只把问题打到 stdout，
        /// 由 agent 在当前对话框里问用户
        #[arg(long)]
        off: bool,
        /// 交付报告正文。`--done` 时写进任务备注
        #[arg(long)]
        text: Option<String>,
        /// 内部命令：bridge 回写本轮子任务用量，作为任务备注最后一行
        #[arg(long, hide = true)]
        usage: Option<String>,
        /// 静默：改状态/写备注/同步「待回复」字段照常，但不发邮件。
        /// 只有真正提问 `-q` 默认发邮件；`--done` 与 lead report 一律静默。
        #[arg(long)]
        silent: bool,
    },
    /// lead 单任务：开工建任务 / 汇报+提问（say 与 ask 同义）/ collect 收集子任务结论
    Lead {
        /// 动作：start 建任务 / report 汇报并提问（别名 say/ask）/ collect 收子代理结论
        action: String,
        /// collect 用：单个子代理 tag aN；省略则汇总当前会话全部已 OK 未上报的子任务
        #[arg(value_name = "aN")]
        target: Option<String>,
        /// start 忽略（标题固定 lead: <session_id>）；report 的内容
        #[arg(long)]
        text: Option<String>,
        /// 报表内容也从 stdin 读
        #[arg(long)]
        file: Option<String>,
        /// collect aN 用：本会话所有活动子任务都 OK 时自动汇总上报一条
        #[arg(long)]
        auto: bool,
    },
    /// 继续（只看一眼）：读回你在 Teambition 任务里的评论，状态改回「进行中」
    Reply { #[arg(value_name = "task_id")] claim_id: String },
    /// 登记当前会话标识。同一目录要跑多个会话时用 --name 区分
    Hello {
        /// 会话标识，缺省自动生成（如 s-3f2a1c）
        #[arg(long)]
        name: Option<String>,
    },
    /// 列出所有「待回复」的任务：谁在等、等了多久、问了什么
    Inbox {
        /// 只看某个会话占的任务（默认全部）
        #[arg(long)]
        agent: Option<String>,
    },
    /// 等下一条回复：确保常驻监听在跑，读到新回复就退出（退出即唤醒会话）
    Wait {
        /// 任务 id（--off 时可以省略）
        #[arg(value_name = "task_id")]
        claim_id: Option<String>,
        /// --once 时的单轮最长等待秒数（默认 540）
        #[arg(long)]
        timeout: Option<u64>,
        /// 轮询间隔秒数（默认 5）
        #[arg(long)]
        interval: Option<u64>,
        /// 只等一轮，到点退出码 2。默认常驻：不因超时退出，用户回一句才返回
        #[arg(long)]
        once: bool,
        /// 内部用：常驻监听本体，由 ask / wait 自动拉起，别手敲
        #[arg(long, hide = true)]
        listen: bool,
        /// 直连模式：不轮询 Teambition，直接返回（直连模式下本来就不需要等）
        #[arg(long)]
        off: bool,
    },
    /// 查看常驻监听期间记下的用户回复（执行中收到的那几句也在这里）
    Events {
        /// 只看某条任务（task_id）
        claim: Option<String>,
        /// 显示最近几条（默认 20）
        #[arg(long)]
        limit: Option<usize>,
        /// 看原文（默认只出分流卡：分类/字数/摘要）
        #[arg(long)]
        full: bool,
    },
    /// 心跳已取消，无需 beat（兼容旧脚本保留命令）
    #[command(hide = true)]
    Beat { #[arg(value_name = "task_id")] claim_id: String },
    /// 把会话记录 / 结论覆盖写入任务备注（每次整段替换）。评论留给用户，agent 不写
    Note {
        #[arg(value_name = "task_id")]
        claim_id: String,
        /// 要追加的文字
        #[arg(long)]
        text: Option<String>,
        /// 从文件读(和 --text 二选一，同时给以 --file 为准)
        #[arg(long)]
        file: Option<String>,
    },
    /// 邮件：检查配置 / 发一封测试信 / 收一次回信
    Mail {
        /// 动作: status(只看配置) | test(发测试信) | check(收一次回信) | resend(重发某条任务的通知)
        #[arg(default_value = "status")]
        action: String,
        /// resend 时指定任务 id
        #[arg(value_name = "task_id")]
        arg: Option<String>,
    },
    /// 调试：直接调任意 Teambition MCP 工具，打印原始 JSON
    Raw {
        /// 工具名，如 teambition.project.file-list
        #[arg(default_value = "")]
        tool: String,
        /// JSON 参数，如 '{"projectId":"xxx"}'
        #[arg(long)]
        args: Option<String>,
        /// 列出全部可用工具名
        #[arg(long)]
        list: bool,
    },
    /// 退回队列：状态改「未完成」并挪回看板列「未完成」（主动放弃）
    Release {
        #[arg(value_name = "task_id")]
        claim_id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// 回收超时会话（心跳回收已取消，保留命令兼容；当前不回滚任务）
    #[command(hide = true)]
    Sweep {
        /// 无视超时，强制回收所有进行中的 claim
        #[arg(long)]
        force: bool,
    },
    /// 把已领任务转为「已解决」
    Done { #[arg(value_name = "task_id")] claim_id: String },
    /// 把已领任务转为「已完成」
    Close { #[arg(value_name = "task_id")] claim_id: String },
    /// 生成给 agent 的调用文案(中文准本 / 英文省 token 版 + 已启用 skill 名字列表，不含 skill 全文)
    Prompt {
        /// 项目 id。省略则按 .tba/project 绑定解析；和 --name 二选一
        #[arg(long)]
        project: Option<String>,
        /// 项目名。给了但项目不存在就新建（幂等）。--project 优先于 --name
        #[arg(long)]
        name: Option<String>,
        /// 本次任务描述。给了就写进文案，agent 会新建任务直接开工；不给就让 agent 去队列领
        #[arg(long)]
        task: Option<String>,
        /// 本次任务正文文件(markdown)。和 --task 同时给时，正文以文件为准
        #[arg(long)]
        task_file: Option<String>,
        /// 只打印「项目接入文案」：让 agent 先扫仓库列出候选项目名、由用户拍板，再建项目。
        /// 不解析也不新建项目。--name 给了就固定用那个名字
        #[arg(long)]
        init: bool,
    },
    /// 项目共享记忆（存在 Teambition「项目记忆」任务的备注里，云端跨设备）
    Memory {
        #[arg(long)]
        project: String,
        /// 追加一条到某节（默认「踩坑」）
        #[arg(long)]
        append: Option<String>,
        /// 从文件读内容追加（长文本用，和 --append 二选一）
        #[arg(long)]
        file: Option<String>,
        /// 分节：红线 / 决策 / 踩坑（默认「踩坑」）
        #[arg(long, default_value = "")]
        section: String,
        /// 覆盖整节：归档该节的旧记忆任务，再写一条新的（需配 --force）
        #[arg(long)]
        overwrite: Option<String>,
        /// 红线/决策是价值判断，只有用户能改：写它们或覆盖整段需要这个
        #[arg(long)]
        force: bool,
        /// 打开本项目的 tb 共享记忆
        #[arg(long)]
        on: bool,
        /// 关闭本项目的 tb 共享记忆（记忆任务仍留在 Teambition 上）
        #[arg(long)]
        off: bool,
        /// 看状态：开关 / 记忆状态 / 各节条数与字数
        #[arg(long)]
        status: bool,
        /// 读旧的本地记忆目录（迁移前的 data/projects/<id>/memory/）
        #[arg(long)]
        local: bool,
        /// 把本地旧目录内容一次性并进云端记忆（不删本地）
        #[arg(long)]
        import_local: bool,
        /// 建记忆状态（mem）并检查（幂等，可反复跑）
        #[arg(long)]
        init: bool,
    },
    /// 查看 MCP 工具列表和角色识别结果
    Tools {
        #[arg(long)]
        refresh: bool,
        /// 输出每个工具的完整 inputSchema(JSON)。排查参数问题时用
        #[arg(long)]
        json: bool,
        /// 只输出 [tool_overrides] 片段：识别不对时贴进 data/config.toml
        #[arg(long)]
        overrides: bool,
    },
    /// 以 MCP server (stdio) 运行。给 agent 挂载用
    Serve,
    /// 打印 MCP 配置片段；--install 合并写进 WorkBuddy 的 mcp.json
    Mcp {
        /// 把 tba 写进本机 WorkBuddy 的 MCP 配置（不覆盖别的 server）
        #[arg(long)]
        install: bool,
    },
    /// 清空当前 DSH lead 会话的上下文（保留子代理与 session log）
    Clear,
    /// 设备接入：查 tba / token / MCP / 工作区状态。没 token 就开窗口让人自己填。
    /// 不建项目、不领任务、不联网。第一次会话专用。
    #[command(visible_alias = "setup")]
    Onboard,
    /// 打开 egui 窗口
    Ui,
    /// 截图存 png。BitBlt 抓屏，后台窗口也能截，不用把窗口提到前台
    Shot {
        /// 输出路径。目录不存在会自动建
        #[arg(long, default_value = "shot.png")]
        out: String,
        /// 窗口标题（包含匹配，取第一个可见窗口）。不给就截全屏
        #[arg(long)]
        title: Option<String>,
        /// 直接给窗口句柄，优先于 --title
        #[arg(long)]
        hwnd: Option<isize>,
        /// 压缩级别: fast(默认，毫秒级) | balanced | high(更小更慢)。都是无损
        #[arg(long, default_value = "fast")]
        level: String,
    },
    /// 通用能力：git。status 看状态 / main(别名 update) 提交并推送 /
    /// create 建 GitHub 仓库并推送（不用装 gh）/ tag 打标签
    Git {
        /// status | main | update | create | tag
        #[arg(default_value = "status")]
        action: String,
        /// main 的提交信息
        #[arg(long, short = 'm')]
        message: Option<String>,
        /// 推到哪个分支（默认 origin/HEAD 指向的，再默认 main）
        #[arg(long)]
        branch: Option<String>,
        /// GitButler 项目里额外跑 but land，直接落到目标分支
        #[arg(long)]
        land: bool,
        /// tag 动作的参数，如 v0.2.0（可省略 v）
        #[arg(long)]
        tag: Option<String>,
        /// create 用：仓库名。缺省用当前目录名（中文/空格洗成 -，全中文要显式给名）
        #[arg(long)]
        name: Option<String>,
        /// create 用：建私有仓库（默认公开）
        #[arg(long)]
        private: bool,
        /// create 用：远端名，默认 origin
        #[arg(long, default_value = "origin")]
        remote: String,
        /// 只打印将要执行的命令，不执行
        #[arg(long)]
        dry: bool,
    },
    /// 通用能力：发版。打 tag -> 推；默认不等 CI，--watch 才等并列出产物。
    /// 注意：`release <task_id>` 是「退回队列」，发版是 `publish`
    #[command(name = "publish", visible_alias = "rel")]
    Publish {
        /// 版本号或 tag，如 0.2.0 / v0.2.0。缺省读 Cargo.toml 的 version
        #[arg(long)]
        tag: Option<String>,
        /// 等 CI 跑完并列出产物（要 GitHub token）。默认不等 CI；CI 失败用户会反馈
        #[arg(long)]
        watch: bool,
        /// owner/repo。缺省从 origin 解析
        #[arg(long)]
        repo: Option<String>,
        /// 只打 tag，不推送
        #[arg(long)]
        no_push: bool,
        /// 只生成 .github/workflows/release.yml（windows x64 + arm64 MSVC）
        #[arg(long)]
        init: bool,
        /// --init 时覆盖已存在的 workflow
        #[arg(long)]
        force: bool,
        /// --watch 最多等多少秒（默认 300，别超过 shell 工具上限）
        #[arg(long, default_value = "300")]
        timeout: u64,
    },
    /// 删除 skill（归档那条任务，Teambition 没有硬删除）
    SkillRm {
        #[arg(long)]
        project: String,
        #[arg(long)]
        name: String,
    },
    /// 内置模板已移到本地能力库：这里只做指路（tba cap list）
    SkillTpl,
    /// 通用能力（本地、跨项目）：增删改查 + 开关。agent 用 list 看目录、用名字读正文
    #[command(name = "cap", visible_alias = "caps")]
    Cap {
        /// list | show | add | edit | rm | on | off | restore | path。
        /// 缺省 list；也可以直接写能力名（等同 show）
        action: Option<String>,
        /// 能力名（show / add / edit / rm / on / off / restore 用）
        name: Option<String>,
        /// 一句话说明（写「什么时候用」；开工文案里一行一条给 agent 看）
        #[arg(long)]
        summary: Option<String>,
        /// 正文：文件路径，或 `-` 读 stdin。add 不给留空，edit 不给保留原文
        #[arg(long)]
        body: Option<String>,
        /// 新建/修改时把这条能力关掉
        #[arg(long)]
        off: bool,
        /// 常驻：开工文案里标【常驻】，给「动手前就得知道」的红线用（如禁止弹命令行）
        #[arg(long)]
        always: bool,
        /// 取消常驻
        #[arg(long = "no-always")]
        no_always: bool,
    },
    /// 报本机已配好的工具路径：MSVC / Windows SDK / git / GitButler，含来源(环境变量/手动指定/自动探测)。
    /// agent 接手一台新设备时先跑这个，知道去哪调用这些工具，不用自己扫盘或问。
    #[command(name = "where", visible_aliases = ["paths"])]
    Where,
    /// Show this session's agent map before dispatch: aN tag, task label, reuse advice.
    /// Run tba agent-map before dispatch; assign by advice & sub-agent relevance.
    /// Reads DSH projection cache; prints no token numbers. Advice: "can use" / "do not reuse".
    /// Degrades gracefully when the cache is missing.
    AgentMap,
    /// 查任务报告入口（保留；当前无子命令）
    Get,
    /// 自检：令牌 / PATH / git / GitButler / 字体 / 轮询参数一次全列出来
    Doctor,
    /// 一键启动本会话的 mortis 后台（bridge + tba sub；memory 用户自启）。
    /// 仓库路径取 TBA_MORTIS_REPO 环境变量，或 config.toml 的 mortis_repo 字段。
    Mortis,
}

fn main() {
    // 只有显式 `tba ui` 是窗口模式。不带子命令是 CLI 自举（陌生 agent 敲 `tba`
    // 就要能跑），不能在这里把控制台藏掉——stdout 得留给调用方。
    if gui_intent() {
        crate::ui::hide_console();
    }
    if let Err(e) = crate::cmds::run() {
        eprintln!("错误: {e}");
        let _ = std::io::Write::flush(&mut std::io::stderr());
        std::process::exit(1);
    }
    // CLI 打完输出就退：别把时间耗在 reqwest / native-tls 后台 runtime 的
    // Drop 收尾上（常驻 tba sub 只在监听自然结束后走到这里，不受影响）。
    let _ = std::io::Write::flush(&mut std::io::stdout());
    let _ = std::io::Write::flush(&mut std::io::stderr());
    std::process::exit(0);
}

/// 这次启动是不是「开窗口」：只有显式 `ui` 一个子命令。
/// 双击入口已由 tbagui.exe 承担（安装包快捷方式指向它）。
fn gui_intent() -> bool {
    let mut args = std::env::args_os().skip(1);
    matches!((args.next(), args.next()), (Some(a), None) if a == "ui")
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, Parser};

    // 派活前先跑 agent-map 的英文建议句要在 CLI help（prompt 相关模板）里。
    #[test]
    fn cli_help_has_dispatch_advice_sentence() {
        let help = Cli::command().render_help().to_string();
        let en = "Run tba agent-map before dispatch; assign by advice & sub-agent relevance";
        assert!(help.contains(en), "CLI help 缺英文派活建议句: {help}");
    }

    // get 保留为入口，但 status 子命令已删除。
    #[test]
    fn cli_get_has_no_status_subcommand() {
        let mut cmd = Cli::command();
        let get = cmd.find_subcommand_mut("get").expect("get 命令应保留");
        let help = get.render_help().to_string();
        assert!(!help.contains("status"), "get help 不该列出 status: {help}");
        assert!(Cli::try_parse_from(["tba", "get", "status", "a1"]).is_err(), "tba get status 应被拒绝");
    }

    // 子代理用量随最终答复一起回写；--usage 是内部参数，不进公开 help。
    #[test]
    fn cli_ask_accepts_hidden_usage_flag() {
        let parsed = Cli::try_parse_from(["tba", "ask", "task-2", "--done", "--text", "OK Done", "--usage", "用量 3K tok"]).expect("ask 必须接受 bridge 传来的 --usage");
        match parsed.cmd {
            Some(Cmd::Ask { usage, .. }) => assert_eq!(usage.as_deref(), Some("用量 3K tok")),
            _ => panic!("期望 Ask 子命令"),
        }
        assert!(!Cli::command().render_help().to_string().contains("--usage"), "内部参数不该出现在顶层 help");
    }

    #[test]
    fn cli_sub_accepts_lead_option() {
        let parsed = Cli::try_parse_from(["tba", "sub", "--lead", "2"]).expect("sub 必须接受 --lead");
        match parsed.cmd {
            Some(Cmd::Subagent { lead, target, mortis_ws, no_mortis_ws, .. }) => {
                assert_eq!(lead, Some(2));
                assert!(target.is_none());
                assert!(!mortis_ws, "普通 tba sub 默认不主动连 mortis WS");
                assert!(!no_mortis_ws);
            }
            _ => panic!("期望 Subagent 子命令"),
        }
    }

    #[test]
    fn cli_sub_mortis_accepts_lead_option() {
        let parsed = Cli::try_parse_from(["tba", "sub", "mortis", "--lead", "1"]).expect("sub mortis 必须接受 --lead");
        match parsed.cmd {
            Some(Cmd::Subagent { lead, target, .. }) => {
                assert_eq!(lead, Some(1));
                assert_eq!(target.as_deref(), Some("mortis"));
            }
            _ => panic!("期望 Subagent 子命令"),
        }
    }

    // 派活统一走 tba_dispatch；CLI 只保留 list/complete/show 的可见指引。
    #[test]
    fn cli_help_points_to_tba_dispatch() {
        let help = Cli::command().render_help().to_string();
        assert!(help.contains("tba_dispatch({tag,title,brief})"), "CLI help 缺 tba_dispatch: {help}");
        assert!(!help.contains("tba task sub --tag aN"), "CLI help 不该再教 task sub: {help}");
        let mut task_cmd = Cli::command();
        let task_help = task_cmd
            .find_subcommand_mut("task")
            .map(|c| c.render_help().to_string())
            .unwrap_or_default();
        assert!(task_help.contains("list | complete"), "task help 缺 list/complete: {task_help}");
    }
}
