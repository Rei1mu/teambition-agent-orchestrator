# relaunch-listener：tba sub 监听安全重挂报告

范围：只读排查 + 安全重挂。未改源码、未杀任何进程、未执行 tba done/close/ask/refresh、未重启 DSH。

## 执行与证据

1. serve_list() 初始返回 []：没有 running 且 label='tba sub' 的 job，无需 serve_kill。
2. Get-CimInstance Win32_Process -Filter "name='tba.exe'" 只有一条：
   - PID 74084，命令行 `C:\Users\user\tba\tba.exe serve`（不含 ' sub'，含 ' serve'）。这是回复聚合器，未停止。当前无 `tba.exe sub` 进程。
3. .pid 文件 `C:\Users\user\tba\data\sub\3940a90a946a-mcp.pid` 内容为单行 `41660`。
   - Get-CimInstance -Filter "ProcessId=41660" 返回 ABSENT：该 PID 不存在。
   - 用 FileShare.None 打开 .lock 与 .pid 均成功（OPENABLE_NO_EXISTING_HANDLE）：无进程持有文件锁。
4. 确认过期死 PID、无 sub 持锁后，仅删除该 .pid（DELETED_STALE_PID）；未删 .lock（DELETE 后 LOCK_EXISTS=True）。
5. 只调用一次 tools.serve_start()，得到 jobId `serve-11afa3e7a36e4e85`。随后非阻塞 serve_list + serve_output 连续读两次（间隔 5 秒）：
   - kind='serve'，label='tba sub'。
   - 两次 status 均为 'completed'，detail='exit code: 0'；startedAt 1795368919013，finishedAt 1795368920744（约 1.7 秒后退出）。
   - serve_output 的 text 为空，未出现 '常驻监听已挂上'。
   - 完成通知 stderr 原文：`tba sub：本工作区已有监听且无法接管（锁被占、无有效 PID），退出。要重挂先停掉旧的。`
6. 未反复重试 serve_start。失败后复查：CIM 仍只有 PID 74084 的 `tba.exe serve`；.pid 文件不存在；.lock 文件仍存在。

## 判定

fail。按安全流程清理过期 .pid 后单次重挂仍秒退，stderr 明确为锁占用/无有效 PID。当前进程列表里没有可见的 `tba.exe sub`，需要 lead 进一步排查启动瞬间的并发 sub 或其他持锁来源；本代理不再重试、不再动进程。

REPORT=D:\dev\mcp\.archive-tmp\relaunch-listener.md; claim=none; status=fail