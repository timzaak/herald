/**
 * Compile paraglide with the exact options the vite/vitest plugins use
 * (see the paraglideVitePlugin blocks), including localStorageKey — the
 * paraglide-js CLI has no flag for it, so a CLI compile silently regenerates
 * src/paraglide with the default 'PARAGLIDE_LOCALE' key and breaks locale
 * persistence. Outputs must stay byte-identical to the plugin compile, and
 * writes must be incremental (seeded previousCompilation, mirroring the
 * plugins' seedPreviousCompilationFromOutdir): a full ~1k-file rewrite makes
 * a running vite dev server reload on every file event and wedges e2e runs.
 */
import { createHash } from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { compile } from '@inlang/paraglide-js'

const outdir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../src/paraglide')

/** Hash map of the existing output dir in writeOutput's own format. */
function seedPreviousHashes(directory) {
  if (!fs.existsSync(directory)) return undefined
  const hashes = {}
  const walk = (dir, prefix) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const relative = prefix ? `${prefix}/${entry.name}` : entry.name
      if (entry.isDirectory()) {
        walk(path.join(dir, entry.name), relative)
      } else if (entry.isFile()) {
        const content = fs.readFileSync(path.join(dir, entry.name), 'utf-8')
        hashes[relative] = createHash('sha256')
          .update(content + path.resolve(directory, relative))
          .digest('hex')
      }
    }
  }
  walk(directory, '')
  return hashes
}

await compile({
  project: './project.inlang',
  outdir: './src/paraglide',
  strategy: ['localStorage', 'baseLocale'],
  localStorageKey: 'herald-locale',
  emitTsDeclarations: true,
  // 与 dev server 插件编译逐字节一致（unplugin.js：非 production →
  // locale-modules；vite 环境 → import.meta.env SSR 表达式）
  outputStructure: 'locale-modules',
  isServer: "import.meta.env?.SSR ?? typeof window === 'undefined'",
  // 增量写盘：不清空目录，只写 diff；否则触发 vite 全站重载风暴
  cleanOutdir: false,
  previousCompilation: { outputHashes: seedPreviousHashes(outdir) },
})
