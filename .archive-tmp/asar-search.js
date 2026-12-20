const fs = require('fs');
const path = require('path');
const [root, ...terms] = process.argv.slice(2);
const lowerTerms = terms.map(t => t.toLowerCase());
const MAX = 1024 * 1024;
function walk(dir) {
  let ents = [];
  try { ents = fs.readdirSync(dir, { withFileTypes: true }); } catch (e) { return; }
  for (const e of ents) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) { walk(p); continue; }
    if (!/\.(ts|tsx|js|jsx|json|md|ya?ml)$/.test(e.name)) continue;
    let st; try { st = fs.statSync(p); } catch { continue; }
    if (st.size > MAX) continue;
    let text; try { text = fs.readFileSync(p, 'utf8'); } catch { continue; }
    const lines = text.split(/\r?\n/);
    let hits = [];
    for (let i = 0; i < lines.length; i++) {
      const l = lines[i];
      if (lowerTerms.some(t => l.toLowerCase().includes(t))) hits.push((i+1) + ': ' + l.slice(0,300));
    }
    if (hits.length) {
      console.log('FILE ' + p);
      for (const h of hits.slice(0, 25)) console.log('  ' + h);
      if (hits.length > 25) console.log('  ... ' + (hits.length-25) + ' more');
    }
  }
}
walk(root);