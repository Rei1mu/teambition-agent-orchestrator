# tba 提示词最终状态报告（agent-2 / clm-18ea782b699a2e54-0）

## 结论

按用户新文案逐字替换了 AGENTS.md 生成模板的入口段：原 tba 介绍段并入「## 任务队列入口」块，原「**工具**」「**流转**」「**lead 单任务**」「**lead: 任务状态**」四段被「**tba ask**」「**lead单独一个task**」取代。其余生成块（## 默认回复风格：简洁）不动；begin/end 标记保留，版本保持 0.2.82；MSVC 全量离线单测 235 passed / 0 failed；未部署 exe，未跑 tba note/ask。

## 本轮改动（src/ops.rs）

### 1. 入口模板逐字替换
- 新块从「## 任务队列入口」开始，紧接着：tba sub = 直接 `serve_start()`.（英文句点）、tba 是本机已安装的命令行工具,在PATH里.别搜 exe、别读 `.tba/`。（英文逗号/句点）、`tba --help` 可查看全部命令。只有用户明确要求排查时才 `tba doctor`.（英文句点）。
- **tba ask** 段：普通 `ask -q`=待回复；`ask --done`=已解决；用户回 1=已完成，回 2=tba memory 写进tba的项目记忆,回3+=agent提供的其他选项。
- **lead单独一个task** 段：首次派子代理前先给自己 `tba lead start "<≤20字主题>"`……同一工作区只留一条活动 lead，汇报和提问统一用 `tba lead report "<内容>"`……**lead: 回 1 = 同会话task整批转已完成，tba会自动转**（保留 `lead_finalize_peers`：同会话子任务统一 close），lead禁自己 done/close。
- 保留原有后续段落：交回与回复、收到用户回复自己判断分派、派子代理、主代理不自己写、Lead 瘦身、通用能力。
- 原 bootstrap 介绍段不再单独生成：删除 bootstrap_block()/bootstrap_body() 及其拼装，只保留 BOOTSTRAP_MARK 常量供旧文件迁移使用。begin/end 版本标记与版本门不变。
- LEAD_STATE_RULE 常量未删：子代理简报仍用它；只是不再出现在 AGENTS.md 入口块。
- 上一轮的「## 编码纪律」块与「tba sub 常驻监听必须用 serve_start()」段仍保持删除状态。

### 2. 断言同步
- entry_file_has_lead_single_task_rule：改查 lead单独一个task、首次派子代理前先给自己、tba sub = 直接 `serve_start()`.、用户回 1=已完成、回 2=tba memory 写进tba的项目记忆、回3+=agent提供的其他选项、lead禁自己 done/close、lead: 回 1 = 同会话task整批转已完成，tba会自动转；删掉旧「lead 单任务 / lead: 任务状态 / ask --done 收尾提问进已解决」等断言。
- entry_file_states_reply_one_means_closed：改查用户回 1=已完成、回 2=tba memory、回3+=agent提供的其他选项、只有用户能 done/close；删掉旧「含已解决升级 / tba done / tba close」断言。
- 迁移夹具中的旧文案保留，继续验证旧块能被清掉。

## 验证

1. MSVC 环境（按 AGENTS.md 设置 PATH/LIB），工作目录 D:\dev\mcp：cargo +stable-x86_64-pc-windows-msvc test --offline
2. 结果：test result: ok. 235 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out；编译 tba-cli v0.2.82 成功。
3. 过程中曾因删除 bootstrap 函数时连带删掉 strip_* helper 与 ULTRACAVE_BODY 导致编译报错；已从 HEAD 恢复这些共享函数并按当前风格文案重建 ULTRACAVE_BODY，复跑全绿。
4. 静态复核：src/ops.rs 不再引用 bootstrap_body()；版本仍为 0.2.82；未部署 exe；未执行 tba note/ask（claim 已收尾）。

## 产物

- 修改文件：src/ops.rs
- 本报告：docs/tba-sub-prompt-fix-report.md
