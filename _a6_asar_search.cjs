
const fs=require('node:fs'),path=require('node:path');
const base=path.join(process.env.DSH_INSTALL_DIR,'..');
const terms=["'subagents'",'"subagents"','subagent/created','subagents.create','spawnSubagent','createSubagent'];
let count=0;
for(const d of fs.readdirSync(base)){
 const dir=path.join(base,d);
 try{if(!fs.statSync(dir).isDirectory())continue}catch{continue}
 const files=[];
 const walk=(p,depth)=>{ if(depth>3||count>300)return; let es; try{es=fs.readdirSync(p,{withFileTypes:true})}catch{return}; for(const e of es){ const f=path.join(p,e.name); if(e.isDirectory()){ if(!/node_modules|docs|skills|\.git|locales/.test(e.name))walk(f,depth+1) } else if(/\.(js|ts|d\.ts|md)$/.test(e.name)){ try{ if(fs.statSync(f).size<250000)files.push(f)}catch{} } } };
 walk(dir,0);
 for(const f of files){ let s; try{s=fs.readFileSync(f,'utf8')}catch{continue}; const lines=s.split(/\r?\n/); const hits=[]; lines.forEach((l,i)=>{ if(terms.some(t=>l.includes(t)))hits.push((i+1)+': '+l.trim().slice(0,150)) }); if(hits.length){ count++; console.log('FILE',path.relative(base,f)); console.log(hits.slice(0,6).join('\n')) } }
 if(count>300)break;
}
console.log('TOTAL',count);
