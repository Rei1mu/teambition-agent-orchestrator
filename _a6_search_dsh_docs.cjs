const fs = require('node:fs');
const path = require('node:path');
const root = path.join(process.env.DSH_INSTALL_DIR, 'docs');
const terms = ['tokenUsage', 'per-turn', 'per turn', 'totals'];
const out = [];
function walk(dir, depth) {
  if (depth > 5 || out.length > 60) return;
  let entries = [];
  try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch { return; }
  for (const e of entries) {
    if (out.length > 60) return;
    const p = path.join(dir, e.name);
    if (e.isDirectory()) { walk(p, depth + 1); continue; }
    if (!e.isFile() || !/\.(md|mdx|txt|json)$/i.test(e.name)) continue;
    let stat; try { stat = fs.statSync(p); } catch { continue; }
    if (stat.size > 1024 * 1024) continue;
    let text; try { text = fs.readFileSync(p, 'utf8'); } catch { continue; }
    const lines = text.split(/\r?\n/);
    lines.forEach((line, i) => {
      if (out.length > 60) return;
      if (terms.some(t => line.toLowerCase().includes(t.toLowerCase()))) {
        out.push(p.replace(process.env.DSH_INSTALL_DIR, '') + ':' + (i + 1) + ': ' + line.slice(0, 220));
      }
    });
  }
}
walk(root, 0);
console.log(out.join('\n'));
