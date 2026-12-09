# smsg 主动消息链与媒体契约

> 权威契约：子代理显式输出 `smsg(from,botid,msg)`，bridge 与 mortis-memory 全程原样传递，
> 不再取「最后一句话」当回复，也不再唤醒 lead。

## 1. 调用链

1. Koishi 收到群/私聊消息，`@koishi-plugin/mortis-memory` 把图片/视频/音频落地到
   `C:\Users\user\tba\pic\`，并以媒体标记投影进 `MessageFrame.text`（也保留 `segments`）。
2. mortis-memory 派 reply task；`tba/src/mortis_ws.rs` 生成聊天简报，把 `来源(from)` 与
   `botid` 注入子代理，并要求最终答复写成 `smsg(...)`。
3. 子代理 final 中出现 `smsg(from,botid,msg)` 时，`dsh-tba-bridge` 解析它：
   `replyFn` 把 `from/botid/platform/msg/smsg` 与媒体标记原样写入
   `data/mortis-outbox/<task_id>.json`，**不 wake lead、不做 119 字截断**。
4. `mortis_ws.rs` 读 outbox，向 mortis-memory 发 `{"v":2,"type":"smsg",...}` 帧。
5. mortis-memory 用 `task_id` 找回原消息上下文，用 `from/botid` 覆盖回复路由，
   把 `msg` 里的媒体标记解析成 Koishi 元素，发回 `ToKoishi::Reply`。
6. Koishi 插件把 reply 的 image/video/voice 段发回群或个人。

## 2. smsg 接口

```
smsg(from,botid,msg)
```

- `from`：**来源**。群消息=群号，私聊=用户号；对应 `MessageFrame.from`。只允许不含逗号/括号的纯 ID。
- `botid`：**机器人身份 + 平台**，用 Koishi bot key `<platform>:<selfId>` 表示，
  例如 `qq:9001`、`telegram:42`、`discord:777`；冒号前就是平台语义。
  别名归一：`llonebot/onebot/cqhttp → qq`，`telegram → tg`。
- `msg`：第三个逗号到末尾右括号之间的正文，**原样保留**，做媒体标记、换行和括号；
  不截断、不重写、不取末句。bridge 解析出的规范调用串保存在 `smsg` 字段。

示例：

```
smsg(1081241203,qq:9001,收到了 [pic=C:\Users\user\tba\pic\a1.jpg])
```

## 3. 媒体标记（精确格式）

| 标记 | 语义 | 说明 |
| --- | --- | --- |
| `[pic=C:\Users\user\tba\pic\<hash>.<jpg/png/gif>]` | 图片/GIF | 文件名是内容 sha256 + 扩展名，只允许 jpg/png/gif |
| `[video=C:\Users\user\tba\pic\<name>]` | 视频 | `<name>` 不约束扩展名 |
| `[audio=C:\Users\user\tba\pic\<name>]` | 音频 | `<name>` 不约束扩展名 |

目录统一为 `C:\Users\user\tba\pic\`。bridge 只透传字符串，不解析媒体；
mortis-memory 的 `parse_media_text` 把三类标记切成 image/video/voice Segment，
`OutgoingMessage.text` 仍是原字符串（含标记），Koishi 侧按 `path` 生成 file:// 元素发送。
入站媒体也落在该目录：图片按 sha256 命名，视频/音频按识别到的扩展名命名；
文本投影即上述标记，供子代理继续原样引用。

## 4. 线格式

bridge 写 `mortis-outbox/<task_id>.json`（smsg 链）：

```json
{
  "taskId": "mortis-abc123",
  "text": "消息正文（含媒体标记）",
  "error": "",
  "tag": "qq-1081241203",
  "type": "smsg",
  "from": "1081241203",
  "botid": "qq:9001",
  "platform": "qq",
  "msg": "消息正文（含媒体标记）",
  "smsg": "smsg(1081241203,qq:9001,消息正文（含媒体标记）)"
}
```

mortis_ws → mortis-memory WS 帧：同上加 `v:2` 与 `type:"smsg"`；
`task_id` 用来找回原始消息，`from/botid/platform/msg/smsg` 原样转发。
普通 done 帧保持旧结构，仅用于错误/非聊天任务。

## 5. 行为约束

- 子代理输出 smsg → 只回 IM，不 wake lead、不写 Teambition、不做「最后一句」回退。
- 聊天子代理没有 smsg → 跳过（诊断 `smsg-missing`），不再拿末句当答复。
- 非聊天子代理没有 smsg → 维持原 lead wake 最终答复链。
- 媒体标记在 bridge → outbox → WS → mortis-memory → Koishi 全程原样传递。
- 不修改 `D:\dev\mcp\AGENTS.md` 的 generator 自动块，也不修改 generator 源码。

## 6. 验证

- `dsh-tba-bridge`：`npm test`（smsg 解析、媒体标记原样、不 wake lead）。
- `dsh-tba-bridge/wake dispatch`：`node --test tests/bridge-wake-dispatch.test.mjs`（outbox 元数据）。
- `tba`：`cargo test mortis_ws`（简报注入与 smsg 帧）。
- `koishi-plugin`：`npm run build && npm test`（媒体落盘与标记投影）。
- `mortis-memory`：`cargo test -p mortis-memory`（协议解析与路由覆盖）。
