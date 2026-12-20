const fs=require('node:fs'), path=require('node:path');
const root=path.dirname(process.env.DSH_INSTALL_DIR);
console.log(fs.readdirSync(root).filter(n=>/session|stats|token|usage|subagent/i.test(n)).join('\n'));
