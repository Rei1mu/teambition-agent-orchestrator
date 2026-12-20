const fs = require('fs');
const path = require('path');
const root = 'D:\\dsh\\resources\\app.asar';
const needles = process.argv.slice(2);
function walk(dir) {
  let ents = [];
  try { ents = fs.readdirSync(dir, { withFileTypes: true }); } catch (e) { return; }
  for (const e of ents) {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) walk(p);
    else if (needles.some(n => p.toLowerCase().includes(n.toLowerCase()))) console.log(p);
  }
}
walk(root);
