
const fs=require('node:fs'),path=require('node:path');
const base=path.join(process.env.DSH_INSTALL_DIR,'..');
console.log('BASE',base);
console.log('PKGS',fs.readdirSync(base).slice(0,200).join('\n'));
