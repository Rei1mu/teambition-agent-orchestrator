
const fs = require('node:fs');
const path = require('node:path');
const roots = process.argv.slice(2);
const terms = ['dsh-tba-bridge', 'serve-listeners.v1', 'requestStop', 'owner isolation', 'job belongs', 'job owner'];
const MAX = 2 * 1024 * 1024;
function walk(dir, depth) {
  if (depth > 30) return;
  let entries; try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch { return; }
  for (const ent of entries) {
    const full = path.join(dir, ent.name);
    let st; try { st = fs.statSync(full); } catch { continue; }
    if (st.isDirectory()) { walk(full, depth + 1); }
    else if (st.isFile()) {
      if (st.size > MAX || !/\.(js|cjs|mjs|ts|md|yml|yaml|json)$/.test(ent.name)) continue;
      let txt; try { txt = fs.readFileSync(full, 'utf8'); } catch { continue; }
      for (const t of terms) {
        if (txt.includes(t)) {
          console.log('=== MATCH [' + t + '] ' + full + ' bytes=' + st.size);
          txt.split(/\r?\n/).forEach((ln,i)=>{ if (ln.includes(t)) console.log('  L'+(i+1)+': '+ln.slice(0,400)); });
          break;
        }
      }
    }
  }
}
for (const r of roots) walk(r, 0);
console.log('### DONE');
