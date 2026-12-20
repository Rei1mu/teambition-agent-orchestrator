# UI bundle 安装/承载诊断

## 结论

1. 当前 `desktop` profile 可以安装并启用新的 UI bundle。推荐新建独立 workspace bundle，不要把通用 client UI 改动塞进 `@local/dsh-tba-preset`。
2. `@local/dsh-tba-preset` 已有 `dsh.client` 段和 `client.js`，技术上能继续加 UI；但它的 `cordis.patch.yml` 是 tba/tbaptc agent preset 声明，承载 UI 会让 preset 与界面装饰耦合，属于污染。
3. 当前会话没有 `plugin_manager` 工具，且 tba/tbaptc preset 故意不挂 `tool-plugin-manager`。文档 fallback：在工作区完成 bundle，然后让用户用 **Plugins > Add plugin** 选择本地目录安装。
4. 新装 bundle 通常不需要重启 DSH（可 HMR 激活）；替换已安装包的 JS 需要重启 DSH 才能加载新模块代际。

## 文档依据

- `references/plugin-development.md:3` 插件改动以 bundle 为单位，`install_bundle` 的 `target` 是绝对包目录。
- `references/plugin-development.md:5` 不要手写 profile 的 `package.json` / `cordis.patch.yml`；`plugin_manager` 不在工具里时，工作区完成 bundle，用户用 **Plugins > Add plugin** 安装本地目录；不要为拿工具改 preset。
- `references/plugin-development.md:75` 新 bundle 可 HMR 激活；替换已安装包需重启；`application` / `warnings` 才是生效依据。
- `references/host-plugin.md:3,5-27` bundle manifest 用 `dsh.bundle.patch`；patch 用 `- insert:` 插入唯一 id/name 的行。
- `references/host-plugin.md:31-56` 安装前应提供 locale 的 `meta.title` / `meta.description`、可选 detail 和图标，并导出资源。
- `references/ui-plugin.md:3-5,9-13` UI bundle 在 package.json 加 `dsh.client` 与 `./client` export；Host `index.js` 只需空 `apply`；patch 插入以包名命名的行；浏览器 factory id 等于包名。
- `references/compositions.md:71-79` 新插件代码/profile 级能力应写 workspace bundle；preset 用于 scoped tools、persona、prompt sections、policies。
- `references/composition-reference.md:9-13,20` patch dialect：`insert` 追加行；行有 `id`、`name`、`config`、`disabled` 等。

## 当前 profile 事实

路径：`C:\Users\user\.dsh\profiles\desktop`（package name `dsh-profile-desktop`）。

### 已选 bundles（package.json:23-37）

- `@deepseek-ai/dsh-base`
- `@deepseek-ai/dsh-web-app`
- `dsh-tba-bridge`
- `dsh-sysproxy`
- `dsh-context`
- `dsh-context-diff`
- `@liustack/modsearch`
- `@deepseek-ai/dsh-experimental-plugin-market-bundle`
- `dsh-mcp`
- `@local/dsh-mortis-bridge`
- `@local/dsh-tba-preset`
- `@local/dsh-chat-preset`
- `@local/dsh-pwsh-lite`

依赖（package.json:4-20）还含本地 link：`@deepseek-ai/dsh-client-ui-chat` → `D:/dev/mcp/dsh-client-ui-chat-cost`、`@local/dsh-tba-preset`、`@local/dsh-chat-preset`、`@local/dsh-pwsh-lite`、`@local/dsh-mortis-bridge` 等。说明 profile 已接受 workspace 本地 link bundle。

### profile patch 中显式插件行（cordis.patch.yml）

覆盖/配置行：`ui-settings-account`(`@deepseek-ai/dsh-client-ui-settings-account`)、`ui-chat`(`@deepseek-ai/dsh-client-ui-chat`)、`ui-settings`、`ui-theme`、`agent-preset-registry`、`permission`(`@deepseek-ai/dsh-permission-presets`)、`subagent-model-selection-settings`、`ui-conversation`、`llm-pi-ai`、`web-search-deepseek`、`ui-settings-general`、`web`；禁用行：`dsh-mcp`、`mortis-bridge`；插入行：`mcp-tba`(active)、`mcp-mortis`/`mcp-comfy`(disabled)。其余插件来自已选 bundle 和所选 agent preset。

默认 preset：`agent-preset-registry.selectedDefault: tbaptc`（cordis.patch.yml:39）。

### client 插件挂载方式

- `@deepseek-ai/dsh-client-ui-chat`（本地 link 到 `dsh-client-ui-chat-cost`）在 package.json:30-49 声明 `dsh.client.platform: web` 与长 `inject` 列表，并导出 `./client`；profile patch 再覆盖 `ui-chat` 的 config。
- `@local/dsh-tba-preset` 在 package.json:13-24 同时声明 `dsh.bundle.patch: ./cordis.patch.yml` 和 `dsh.client`：`platform: web`、`immediately: true`、inject 三个服务，并导出 `./client`。
- 它的 `client.js:1-5,48-68` 用 `window.__ModuleLoader__.load` 注册 id 等于包名的 factory；factory inject `jobs/slots/locale`，在 `conversation.session.header.actions` 注入 id `serve-list` 的 badge。
- 这就是当前 client UI 的实际挂载模式：bundle 级 `dsh.client` + `./client` export + Host 空插件行 + 浏览器 factory 注册 slot。

## preset 是否适合承载 client UI

- 技术可行：`dsh.client` 已在 `@local/dsh-tba-preset/package.json`，`client.js` 已有 factory 和 slot 注册；再加一个 slot 注册不必新增 bundle。
- 但不推荐：该包的 `cordis.patch.yml:1-227` 全部是 tba/tbaptc 的 agent preset 声明和策略（第 10 行还明确记录故意不挂 `tool-plugin-manager`）。UI 装饰属于 profile-wide capability，按 compositions.md:79 应独立 bundle。
- 判断：若改动只是现有 `serve-list` badge 的延伸且强依赖 `jobs/slots/locale`，就地扩展可接受；否则新建独立 bundle，避免 preset 升级/裁剪时牵连 UI，也避免 UI 改动污染 agent 行为。

## plugin_manager 可用性与 fallback

- 当前 SDK 的全部直接工具绑定中没有 `plugin_manager`；本会话不能调用它。未调用任何会改变状态的操作。
- 原因也与 preset 设计一致：`dsh-tba-preset/cordis.patch.yml:10` 明确写「tool-plugin-manager：注册 plugin_manager 工具……tba 有 GUI 安装按钮 + CLI，不需要会话内插件管理页」；profile 默认 `tbaptc` 的 preset 插件列表（同文件 126-227）也不含该项。
- 文档 fallback（plugin-development.md:5）：在工作区完成 bundle → 告诉用户 bundle 的绝对目录 → 用户在 **Plugins > Add plugin** 选择本地目录安装。安装动作由 GUI/install_bundle 负责写 profile，不要手改 profile 文件。
- 若 lead 自己的会话有 `plugin_manager`，可直接 `action: install_bundle`，`target` 传绝对包目录。

## 最小实施路径（不写实现文件）

目录：`D:\dev\mcp\dsh-client-ui-tba-extra`（按实际功能改末尾名字；下面 id/name 同步替换）。

`package.json` 关键字段：

```json
{
  "name": "@local/dsh-client-ui-tba-extra",
  "version": "1.0.0",
  "private": true,
  "type": "module",
  "exports": {
    ".": "./index.js",
    "./client": "./client.js",
    "./locale/*.json": "./locale/*.json",
    "./icon": "./icon.svg"
  },
  "files": ["index.js", "client.js", "cordis.patch.yml", "locale/*.json", "docs", "icon.svg"],
  "dsh": {
    "bundle": { "patch": "./cordis.patch.yml" },
    "client": {
      "platform": "web",
      "immediately": true,
      "inject": ["@deepseek-ai/dsh-client-ui-conversation"]
    }
  }
}
```

还需 `index.js` 导出空 `export function apply() {}`；`client.js` 用 `window.__ModuleLoader__.load` 注册 id `@local/dsh-client-ui-tba-extra`，factory 内通过 `ctx.slots.inject` + `ctx.slots.register` 挂目标 slot；locale 提供 `meta.title` / `meta.description`，并提供图标/detail（若暂缺，报告中说明例外）。

`cordis.patch.yml`（bundle 自己的 patch，不是 profile patch）：

```yaml
- insert:
    - id: client-ui-tba-extra
      name: '@local/dsh-client-ui-tba-extra'
```

安装：本会话用 GUI **Plugins > Add plugin** 选择 `D:\dev\mcp\dsh-client-ui-tba-extra`；或由有 `plugin_manager` 的会话执行 `install_bundle`。

重启：全新 bundle 安装通常不需重启 DSH（HMR 可能直接激活）；若是替换/更新已安装包或其 JS，需重启 DSH 加载新模块代际。安装后在新会话/刷新页面验证实际 slot 与显示，不要仅凭 slot id 或进程列表判断。

REPORT=D:\dev\mcp\.archive-tmp\diag-ui-bundle.md; claim=none; status=ok