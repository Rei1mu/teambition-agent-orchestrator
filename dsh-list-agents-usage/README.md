# List agents usage

Host plugin that appends a usage line to the model-facing result of `list_agents`.

It reads DSH's `tokenUsage` projection for the current session and uses the same unit prices as `dsh-client-ui-chat-cost`: uncached input and cache write 0.5 CNY per 1M, cache read 0.02, output 2, with one credit worth 0.07 CNY. The line format is `用量 <tokens> tok ￥<cost>/<credits>积分`.

The plugin adds no model requests and does not change other tools or failed results. It reports session cumulative usage up to the moment of the call, not a per-turn delta. If the projection has no usage yet, the original result is returned unchanged.

Disable or remove the `@local/dsh-list-agents-usage` bundle to stop the behavior.
