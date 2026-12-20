# client.js 未生效排查（只读）

## 结论

自定义顶部计数组件没有生效，根因不是 priority / order，也不是 profile 里的 bundle manifest 缓存旧版，而是 **@local/dsh-tba-preset 的 client 端根本没有进入 DSH 的 client module 图，因此 client.js 没有进入 window.__DSH_BOOT__ 的 entries/batches，factory 没有被注册，更没有运行到 apply()**。

DSH 只扫描“已进入 Loader 的条目”。一个包要成为 client module，必须在 bundle patch 中有一个 **name 为包根 specifier** 的顶层 Loader 行（模板里是 `name: '@local/my-decoration'`），并由该行的 host half 提供可导入的包根模块。当前 tba preset 的 patch 只插入了两个 agent preset 行（`preset-tba`、`preset-tbaptc`），里面引用的都是 `@local/dsh-tba-preset/xxx.js` 子路径插件；没有任何 Loader 行的 name 是裸包名 `@local/dsh-tba-preset`。`client-modules` 明确不接受子路径 / 非裸包名，因此 client.js 没有被扫描到。

截图 `D:\dev\mcp\.archive-tmp\ui-final.png` 仍显示默认“3 个后台任务”，与此结论一致。

## 启动链与文件证据

1. 官方 UI 插件模板要求三件事同时存在：
   - `templates/decoration/package.json:6-19`：exports 同时有 `".": "./index.js"` 与 `"./client": "./client.js"`，并在 `dsh.client` 声明 `platform: 'web'`。
   - `templates/decoration/cordis.patch.yml:1-3`：**顶层 insert 一行** `name: '@local/my-decoration'`。
   - `templates/decoration/index.js:1-2`：无副作用的 host half `export function apply() {}`。
   - `references/ui-plugin.md:3,9,11`：bundle 添加 `dsh.client` 和 `./client` 导出；浏览器产物注册 factory，id 等于包名。

2. DSH 的扫描对象只有 Loader 条目：
   - `docs/subsystems/client-modules.md:94`：包通过 `dsh.client` 加入表，但每个 live row 从自己的 Loader specifier 解析；`docs/subsystems/client-modules.md:96`：activation 枚举所有 Loader entries，按名字 reconcile。
   - 源码 `packages/client/modules/src/index.ts:1043-1080`：`processOne(entryName, entries)` 遍历 `ctx.loader.entries()`；`resolveSource()` 读取 `entry.options.name`。
   - 源码 `packages/client/modules/src/index.ts:891-917`：`resolveMeta()` 读取解析到的 package.json，`parseDshClient()` 校验 `dsh.client`，并要求 `exports["./client"]`。
   - 源码 `packages/client/modules/src/index.ts:931-935`：`locatePkgJson()` 对以 `@` 开头但不是恰好 `@scope/name` 的 specifier、子路径、path、scheme 一律返回 undefined。也就是说 `@local/dsh-tba-preset/identity-shadow.js` 这种子路径行不会产生 client row。
   - `client/ui-plugin-manager/README.md:151`：client 包浏览器半体附着在“specifier 为裸包名”的 Loader row 上。

3. 当前 bundle 的形态缺的就是这个裸包名 Loader 行：
   - `D:\dev\mcp\dsh-tba-preset\package.json:2-24`：包名 `@local/dsh-tba-preset`、version `1.1.9`、`exports["./client"] = "./client.js"`、`dsh.client` 声明存在。
   - 但 `package.json:6-9` 的 exports 只有 `"./client"` 和 `"./*"`，**没有 `".": "./index.js"`**；包根当前不可作为 host half 导入。
   - `D:\dev\mcp\dsh-tba-preset\client.js:1-3`：注册 id 为 `@local/dsh-tba-preset`；`client.js:486-498` 注入 `conversation.session.header.actions` 的 `job-list`，并注册 `tbaJobSplit` locale。文件本身写法符合协议。
   - `D:\dev\mcp\dsh-tba-preset\cordis.patch.yml:16-121,126-226`：只有 `preset-tba` / `preset-tbaptc` 两个 preset 行；内部的 `identity-shadow.js`、`tba-tool-serve.js`、`tba-delegation-rule.js` 都是 preset 的子插件行，不是名为裸包名的顶层 Loader 行。

因此：**package.json 的 dsh.client 和 client.js 是对的，但没有 Loader 行触发扫描；client factory 从未进入 boot manifest。**

## 排除项

### 1. 不是 profile 缓存了旧 manifest / 旧 version

- `C:\Users\user\.dsh\profiles\desktop\package.json:10,34`：依赖与 bundle 选择都存在 `@local/dsh-tba-preset`。
- `C:\Users\user\.dsh\profiles\desktop\pnpm-lock.yaml:23-25`：specifier/version 都是 `link:D:/dev/mcp/dsh-tba-preset`，**没有旧 1.1.x 版本号**。link 包没有锁版本，读的是目标目录当前 package.json。
- `C:\Users\user\.dsh\profiles\desktop\node_modules\@local\dsh-tba-preset\package.json:2-3`：读到的是 version `1.1.9`，与源码目录一致。
- profile glob 未发现 `*manifest*`、`*boot*` 缓存文件；对 profile 搜索 `@local/dsh-tba-preset` 只命中 package.json / pnpm-lock.yaml，没有独立缓存。
- 进程时间：当前 DSH 主进程启动于 `2026-11-23T02:38:23+08:00`；`package.json` 与 `client.js` 最后修改于 `2026-11-23T02:35:00+08:00`。进程晚于文件修改，重启条件已满足。
- 文档 `packages/client/modules/README.md:149`：manifest 原地编辑只会在下一次 entry restart 或 Host restart 生效。这里已经 restart，所以不是“没重启读旧 manifest”。

### 2. 不是 factory 运行失败 / require('react-dom') 不可用

- 由于没有 Loader row，factory 根本没有注册，也未执行到 `require('react')` / `require('react-dom')`。
- `packages/client-ui-renderer/README.md:58` 明确 React、React DOM、Cordis、ui-slots、ui-primitives 在 web shell 的 static module table 中共享；`dsh-context` 的已安装 client bundle 也使用 `require("react-dom")`，说明它不是未声明的外部依赖。
- 对 `C:\Users\user\.dsh` 下 `*.log` / `*.jsonl` 以及 Desktop `plugin-operations/operations.jsonl`、crash log 的只读搜索未发现 client-modules 解析失败、factory 抛错、react-dom 不可用、boot manifest 解析失败记录。`plugin-operations/operations.jsonl:140-152` 只有 2026-11-19 对 `@local/dsh-tba-preset` 的 install/remove，记录 version `1.0.0`；那是历史操作记录，不是当前 lock/manifest。

### 3. 不是 priority / order

当前 `client.js:486-498` 已用同 id `job-list`，`priority: -1`、`order: 21`，仍未显示。按本报告根因，这些字段从未参与比较。

## 最小可靠修法（不在本次会话执行）

针对当前 profile 的 link 目标 `D:\dev\mcp\dsh-tba-preset`：

1. 新增 host half 文件 `D:\dev\mcp\dsh-tba-preset\index.js`：

   ```js
   export function apply() {}
   ```

2. 在 `D:\dev\mcp\dsh-tba-preset\package.json` 的 exports 增加包根映射：

   ```json
   "exports": {
     ".": "./index.js",
     "./client": "./client.js",
     "./*": "./*"
   }
   ```

3. 在 `D:\dev\mcp\dsh-tba-preset\cordis.patch.yml` 末尾增加一个顶层条目：

   ```yaml
   - insert:
       - id: dsh-tba-preset-client
         name: '@local/dsh-tba-preset'
   ```

   id 只需不冲突；关键是 `name` 必须是裸包名。不要写 `@local/dsh-tba-preset/client.js` 或其它子路径。

4. 完全退出并重启 DSH。因为 profile 依赖是 `link:D:/dev/mcp/dsh-tba-preset`，当前 profile **不需要 reinstall / plugin_manager**；重启后 app-boot 重读 bundle patch 和 package manifest，client-modules 重新扫描 Loader 行并读取 client.js。建议把 version 从 `1.1.9` 升到 `1.1.10`，便于通过操作日志/GUI 判断版本。

验证标准：重启后页面 `window.__DSH_BOOT__.entries` 应出现 id `@local/dsh-tba-preset`；`Plugins` 页该 bundle 应显示一个名为 `dsh-tba-preset-client` 的 host 行且 phase 为 active；顶部应显示 `N 个后台任务 · M 个后台监听`。

## 关于 GUI / CLI 安装

- DSH Web 的 **Plugins → Add plugin → Install a third-party plugin** 接受绝对本地路径（`packages/client-ui-plugin-manager/README.md:58,65`）。如果确实要重装，需要用户手动先移除同名旧 link，再添加 `D:\dev\mcp\dsh-tba-preset` 并启用；但对本 profile 没有必要，且当前会话不应执行。
- tba GUI 的“一键安装”不能可靠刷新当前 profile：`src/preset_install.rs:130-136` 写入的是 tba data 同级 `presets/`（本机为 `C:\Users\user\tba\presets\dsh-tba-preset`），而当前 profile link 指向 `D:/dev/mcp/dsh-tba-preset`；`src/preset_install.rs:558-565` 对已登记 dep 不再 pnpm add，因此不会把 link 改到新目录。版本相同还会跳过（`src/preset_install.rs:511-535`）。若走产品化路径，需要先改源码、升 version、重建/部署 tba.exe（文件是编译期 include，`src/preset_install.rs:11-16`），再让用户处理 profile link；这不是本次只读排查的最小修法。
- 本会话没有 `plugin_manager` 工具；未执行任何安装、重启、改 profile、杀进程操作。

## 未验证项

- 直接抓取运行中 `http://127.0.0.1:50903/` 得到 401，未能实时打印 `window.__DSH_BOOT__` 字符串；报告中的“没有进入 boot manifest”是基于 DSH 源码规则、当前 bundle patch 形态和截图一致性的确定性推断。按修法重启后应以验证标准中的 `__DSH_BOOT__` / Plugins 行为复核。
- 未读取浏览器 boot audit 的 `importError()`；当前结论是 factory 未注册，不是注册后报错。
- 搜索范围内没有发现 client module 相关错误日志；日志缺失不能证明浏览器端绝对无错误，但结合源码注册链，已足以定位根因。

REPORT=D:\dev\mcp\.archive-tmp\diag-client-not-loaded.md; claim=none; status=ok