/** Copies build/icon.{ico,icns} + icon-1024.png into src-tauri/icons for the Tauri bundler. */
const fs = require('node:fs')
const path = require('node:path')

const root = path.join(__dirname, '..')
const out = path.join(root, 'src-tauri', 'icons')
fs.mkdirSync(out, { recursive: true })
for (const [from, to] of [
  ['build/icon.ico', 'icon.ico'],
  ['build/icon.icns', 'icon.icns'],
  ['build/icon-1024.png', 'icon.png'],
]) {
  fs.copyFileSync(path.join(root, from), path.join(out, to))
}
console.log('[icons] Copied build/icon.* → src-tauri/icons/')
