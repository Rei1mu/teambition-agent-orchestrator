
const fs = require('node:fs');
const path = require('node:path');
const root = path.join(process.env.DSH_INSTALL_DIR, 'docs', 'user');
const terms = ['tba-bridge/clear','clear','busy','上下文','清空'];
const hits = new Map(terms.map(t => [t, []]));
function walk(dir) {
  let entries;
  try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch { return; }
  for (const e of entries) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) { walk(p); continue; }
    if (!/\.(md|mdx|txt)$/i.test(e.name)) continue;
    let st; try { st = fs.statSync(p); } catch { continue; }
    if (st.size > 1024 * 1024) continue;
    let text; try { text = fs.readFileSync(p, 'utf8'); } catch { continue; }
    text.split(/\r?\n/).forEach((line, i) => {
      for (const t of terms) {
        if (line.toLowerCase().includes(t.toLowerCase()) && hits.get(t).length < 20) {
          hits.get(t).push(p.replace(root, '') + ':' + (i+1) + ': ' + line.slice(0, 200));
        }
      }
    });
  }
}
walk(root);
for (const [t, arr] of hits) {
  console.log('=== ' + t + ' ===');
  console.log(arr.join('\n') || '(none)');
}
