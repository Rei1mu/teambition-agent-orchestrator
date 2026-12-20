
const fs = require('node:fs');
const path = require('node:path');
const roots = process.argv.slice(2);
const terms = [
  'tba sub listener: use serve_start',
  'Start (or reuse) the tba sub listener',
  'Never start or manage this listener',
  'serve_list/serve_output/serve_kill'
];
const MAX = 2 * 1024 * 1024;
let visited = 0, scanned = 0;
function walk(dir, depth) {
  if (depth > 30) return;
  let entries;
  try { entries = fs.readdirSync(dir, { withFileTypes: true }); } catch (e) { return; }
  for (const ent of entries) {
    const full = path.join(dir, ent.name);
    let st;
    try { st = fs.statSync(full); } catch (e) { continue; }
    if (st.isDirectory()) { walk(full, depth + 1); }
    else if (st.isFile()) {
      if (st.size > MAX) continue;
      let txt;
      try { txt = fs.readFileSync(full, 'utf8'); } catch (e) { continue; }
      scanned++;
      for (const t of terms) {
        if (txt.includes(t)) {
          const lines = txt.split(/\r?\n/);
          console.log('=== MATCH term=[' + t + '] file=' + full + ' bytes=' + st.size);
          lines.forEach((ln, i) => {
            if (ln.includes(t) || ln.toLowerCase().includes('serve_start') || ln.toLowerCase().includes('serve_kill')) {
              console.log('  L' + (i+1) + ': ' + ln.slice(0, 500));
            }
          });
          break;
        }
      }
    }
    visited++;
  }
}
for (const r of roots) { console.log('### ROOT ' + r); walk(r, 0); }
console.log('### DONE visited=' + visited + ' scanned=' + scanned);
