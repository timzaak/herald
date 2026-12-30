import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import { tanstackRouter } from '@tanstack/router-plugin/vite'
import tailwindcss from '@tailwindcss/vite'
import { paraglideVitePlugin } from '@inlang/paraglide-js'
import path from 'path'
import { fileURLToPath } from 'url'

const __dirname = path.dirname(fileURLToPath(import.meta.url))

// https://vitejs.dev/config/
export default defineConfig(({ command }) => ({
  plugins: [
    paraglideVitePlugin({
      project: './project.inlang',
      outdir: './src/paraglide',
      strategy: ['localStorage', 'baseLocale'],
      localStorageKey: 'herald-locale',
      // Only emit .d.ts during production builds; `vite dev` doesn't read them
      // and `npm run type-check` runs `scripts/compile-paraglide.mjs` explicitly.
      emitTsDeclarations: command !== 'serve',
    }),
    tailwindcss(),
    tanstackRouter({
      target: 'react',
      autoCodeSplitting: true,
      routeFileIgnorePattern: '__tests__',
    }),
    react(),
  ],
  resolve: {
    alias: {
      '@': path.resolve(__dirname, './src'),
    },
  },
  optimizeDeps: {
    include: [
      '@tanstack/react-query',
      '@tanstack/react-router',
      // driver.js sits behind the onboarding tour's lazy chunk, so the dev
      // dep scanner can miss it and "discover" it on the first tour start —
      // the runtime re-optimization then full-reloads the page mid-tour and
      // the tour never restarts (its request flag lives only in memory).
      // Pre-bundle it at server start so the lazy import always resolves.
      'driver.js',
    ],
  },
  server: {
    host: true,
    allowedHosts: ['.ngrok-free.app', 'local.fornetcode.com'],
    proxy: {
      '/scim/v2': {
        target: 'http://localhost:8080',
        changeOrigin: true,
      },
      '/api': {
        target: 'http://localhost:8080',
        changeOrigin: true,
      },
      // MCP protocol surface and its RFC 9728/8414 discovery documents live
      // on the backend; the dev origin (public_base_url) must route them the
      // same way production's single-origin deployment does.
      '/mcp': {
        target: 'http://localhost:8080',
        changeOrigin: true,
      },
      '/.well-known': {
        target: 'http://localhost:8080',
        changeOrigin: true,
      },
    },
  },
}))
