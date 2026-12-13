/**
 * Production build for Cloudflare Pages using the project-local Nuxt CLI (not npx nuxi).
 * Sets NUXT_IGNORE_LOCK so a stray `npm run dev` does not block production builds.
 *
 * Post-build: esbuild bundles dist/_worker.js/index.js (Rollup entry + its dynamic-import
 * chunks) into a single pre-bundled file. This is necessary because:
 *   - Nitro CF Pages preset generates separate Rollup chunks for each page component
 *   - Wrangler/CF Pages only follows *static* imports when bundling _worker.js/
 *   - Dynamic imports to page chunks therefore resolve to null at runtime → Vue Router
 *     throws "Couldn't resolve component"
 *   - Setting rollupConfig.output.inlineDynamicImports: true in Rollup causes circular-
 *     dependency reordering that crashes CF's validator ("Cannot read properties of
 *     undefined (reading 'bind')")
 *   - esbuild (used here post-Rollup) handles the same circular deps gracefully and
 *     produces a pre-bundled single file that Wrangler deploys without re-bundling
 */
import { spawnSync } from 'node:child_process'
import { appendFileSync, existsSync, renameSync, rmSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const appRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const nuxtBin = path.join(appRoot, 'node_modules', 'nuxt', 'bin', 'nuxt.mjs')

process.env.NUXT_IGNORE_LOCK = '1'

// ── Step 1: Nuxt build ────────────────────────────────────────────────────────
const buildResult = spawnSync(
  process.execPath,
  ['--max-old-space-size=8192', nuxtBin, 'build', '--preset=cloudflare_pages'],
  { cwd: appRoot, stdio: 'inherit', env: process.env },
)

if (buildResult.status !== 0) {
  process.exit(buildResult.status ?? 1)
}

// ── Step 2: esbuild post-bundle ───────────────────────────────────────────────
// Bundle dist/_worker.js/index.js + all its dynamic-import chunks into a single
// pre-bundled ESM file so Wrangler deploys it as-is without re-bundling by CF.

const workerDir = path.join(appRoot, 'dist', '_worker.js')
const entryFile = path.join(workerDir, 'index.js')

if (!existsSync(entryFile)) {
  console.error(`[post-build] ERROR: ${entryFile} not found — skipping esbuild step`)
  process.exit(1)
}

console.log('[post-build] Bundling _worker.js/index.js with esbuild...')

const esbuildBin = path.join(appRoot, 'node_modules', '.bin', 'esbuild')
const outFile = path.join(workerDir, 'index.bundled.js')

const esbuildResult = spawnSync(esbuildBin, [
  entryFile,
  '--bundle',
  '--format=esm',
  '--platform=browser',
  // CF Workers built-ins — do not try to resolve from node_modules
  '--external:cloudflare:*',
  // Node built-ins are already polyfilled by Nitro/unenv in the Rollup output;
  // mark external so esbuild does not double-process them.
  '--external:node:*',
  `--outfile=${outFile}`,
  '--log-level=info',
], {
  cwd: appRoot,
  stdio: 'inherit',
})

if (esbuildResult.status !== 0) {
  console.error('[post-build] esbuild failed')
  process.exit(esbuildResult.status ?? 1)
}

// Convert _worker.js/ directory → _worker.js file so Wrangler deploys
// the pre-bundled ESM as-is without its own esbuild re-bundling pass.
// Must stage via a temp file: can't write to dist/_worker.js while the
// directory with the same name still exists.
const distDir = path.join(appRoot, 'dist')
const workerFile = path.join(distDir, '_worker.js')
const tempFile = path.join(distDir, '_worker.js.tmp')

renameSync(outFile, tempFile)          // move bundle out of the directory
rmSync(workerDir, { recursive: true, force: true })  // delete the directory
renameSync(tempFile, workerFile)       // rename temp → dist/_worker.js (file)

console.log('[post-build] Worker bundle ready as dist/_worker.js (single file).')

// ── Step 3: security headers for prerendered pages ────────────────────────────
// Prerendered HTML (the homepage) is served as a static file and never reaches
// server/middleware/security-headers.ts. `_headers` applies to static files only, so
// worker responses do not get duplicates. Headers Pages already adds are left out.
appendFileSync(
  path.join(distDir, '_headers'),
  [
    '',
    '/*',
    '  X-Frame-Options: DENY',
    "  Content-Security-Policy: frame-ancestors 'none'; base-uri 'self'; object-src 'none'",
    '  Strict-Transport-Security: max-age=63072000; includeSubDomains; preload',
    '',
  ].join('\n'),
)
console.log('[post-build] Security headers for static pages added to dist/_headers.')
