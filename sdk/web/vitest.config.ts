import { defineConfig } from 'vitest/config'

export default defineConfig({
  test: {
    // jsdom (not happy-dom): msw/node intercepts vitest's undici globalThis.fetch,
    // which happy-dom's own fetch would bypass. Matches the Herald frontend suite.
    environment: 'jsdom',
    // Node >=25 defines an experimental global `localStorage` that is
    // undefined without --localstorage-file; vitest keeps globals Node
    // already defines, so jsdom's Web Storage never gets installed and the
    // suite crashes on `localStorage.clear`. Turn Node's feature off in the
    // workers so jsdom's implementation wins. Mirrors frontend/vitest.config.ts.
    execArgv: ['--no-experimental-webstorage'],
    globals: true,
    include: ['tests/**/*.test.ts'],
    setupFiles: ['./tests/setup.ts'],
    // Agent reporter (alias of 'minimal'): only failed tests and errors — explicit,
    // so AI-friendly output does not depend on agent environment detection.
    reporters: ['agent'],
  },
})
