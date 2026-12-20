const pkgs = [
  '@deepseek-ai/dsh-token-meter',
  '@deepseek-ai/dsh-session-projection',
  '@deepseek-ai/dsh-agent',
  '@deepseek-ai/dsh-subagent',
  '@deepseek-ai/dsh-tool-subagent',
];
for (const p of pkgs) {
  try { console.log(p, require('node:path').dirname(require.resolve(p + '/package.json', { paths: [process.env.DSH_INSTALL_DIR] }))); }
  catch (e) { console.log(p, 'ERR', e.message); }
}
