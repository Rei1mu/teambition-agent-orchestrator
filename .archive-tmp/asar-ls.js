const fs=require('fs');
const dir=process.argv[2];
for (const e of fs.readdirSync(dir,{withFileTypes:true})) console.log((e.isDirectory()?'D ':'F ')+e.name);