# agent-7 部署验证报告

- claim: clm-18ea895bd4fef51c-0（DISPATCH 来自 lead）
- 任务：部署编译好的 tba.exe / tbagui.exe，并验证 AGENTS.md 生成文案是新版。

## 做了什么
1. 检查运行中的 tba/tbagui 进程：无（NO_RUNNING_TBA），无需 Stop-Process。
2. 覆盖两个文件（均 -Force）：
   - D:\dev\mcp\target\release\tba.exe → C:\Users\user\tba\tba.exe（10698240 字节，09:32:47）
   - D:\dev\mcp\target\release\tbagui.exe → C:\Users\user\tba\tbagui.exe（226816 字节）
3. 未重启 DSH、未动插件配置、未提交推送。

## 验证结果
- 哈希一致（部署 = 编译产物）：
  - tba.exe  SHA256 85018D14D77F8D9E026A063C41C9BA0F433EDAE612900600569734D7EDEA2237（src/dst 相同）
  - tbagui.exe SHA256 A11E993FADEA5C3A1AC43EC4E28CF9130738F77DEC4DF3CA7E328389432C67D6（src/dst 相同）
- 用新部署的 C:\Users\user\tba\tba.exe 在 C:\Users\user\AppData\Local\Temp\tba-verify-agent7 跑 refresh：
  `已刷新 AGENTS.md: …（只刷自动块）` / `EXIT=0`
- 生成 AGENTS.md 第 1 行 begin、第 19 行 end；begin/end 之间正文与 D:\dev\mcp\Untitled-1.txt：
  - 归一化换行后**逐字完全一致**（1669 字符 / 1669 字符）
  - 唯一差异是换行符：fixture 为 16 处 CRLF，生成为 LF（内容、顺序、空格均相同）
- 邮件标题修复在部署二进制中：
  - 部署 tba.exe 内新字符串命中：「需要你确认」×3、「---------- 来源 ----------」×2、「tba sub 说明」×1
  - 源码 src/ops.rs：mail_source_tag（第 3152 行）只取 note 首行 agent-N；mail_subject（第 3176 行）用 `[TB {cid}] 需要你确认：{prefix}{short}`；任务简报模板 {exe} 替代硬编码 tb（第 3820 行起）

## 改动函数清单
本任务**没有改源码**（纯部署 + 验证）。被测到的上游改动来自 agent-2 / agent-5：ENTRY_BODY / mail_source_tag / mail_subject / subagent_workflow_text。

## 编译/测试
本任务按简报不重跑编译与测试；agent-2/5 交接说明「编译与 237 测试已通过，target\release\tba.exe 为最新」。本次以哈希一致 + refresh 逐字比对 + 二进制字符串作为验收证据。

## 剩余/疑问
- 换行符差异（CRLF vs LF）是生成器固定写 LF 导致；若验收要求**原始字节**一致，需另改生成器写 CRLF——本次未改，按「正文逐字一致」判定通过。
- 无需提问用户。
