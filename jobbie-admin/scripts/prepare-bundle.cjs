/**
 * Runs before `tauri build`: makes sure the bundled resources exist so local builds work
 * without secrets. CI writes real values first (env:packaged, update:token).
 *  - build/api.env            → resources/api.env (empty = operator supplies %APPDATA%/JOBBIE Admin/.env)
 *  - build/github-update-token → resources/github-update-token (empty = auto-update disabled)
 */
const fs = require('node:fs')
const path = require('node:path')

const buildDir = path.join(__dirname, '..', 'build')
fs.mkdirSync(buildDir, { recursive: true })

for (const name of ['api.env', 'github-update-token']) {
  const file = path.join(buildDir, name)
  if (!fs.existsSync(file)) {
    fs.writeFileSync(file, '', 'utf8')
    console.warn(`[prepare-bundle] build/${name} missing — bundling an empty file.`)
  }
}
