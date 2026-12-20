
const fs = require('node:fs');
const path = require('node:path');
const root = path.resolve(process.env.DSH_INSTALL_DIR, '..', '..', '..');
const term = 'tba-bridge';
let count = 0;
function walk(dir, depth) {
  if (depth > 12 || count >= 60) return;
  let entries;
  try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch { return; }
  for (const e of entries) {
    if (count >= 60) return;
    const p = path.join(dir, e.name);
    if (e.isDirectory()) { walk(p, depth + 1); continue; }
    if (!/\.(js|cjs|mjs|ts|tsx|json|md)$/i.test(e.name)) continue;
    let st; try { st = fs.statSync(p); } catch { continue; }
    if (st.size > 1024 * 1024) continue;
    let text; try { text = fs.readFileSync(p, 'utf8'); } catch { continue; }
    const lines = text.split(/\r?\n/);
    lines.forEach((line, i) => {
      if (count >= 60) return;
      if (line.toLowerCase().includes(term.toLowerCase())) {
        console.log(p + ':' + (i+1) + ': ' + line.trim().slice(0, 240));
        count++;
      }
    });
  }
}
walk(root, 0);
console.log('TOTAL', count);
