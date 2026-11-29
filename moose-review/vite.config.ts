import { defineConfig } from 'vitest/config'
import vue from '@vitejs/plugin-vue'

// `npm run dev` talks to a running `moosevision serve` (default 127.0.0.1:8080).
const backend = process.env.MOOSE_REVIEW_API ?? 'http://127.0.0.1:8080'

export default defineConfig({
  plugins: [vue()],
  server: { port: 5173, proxy: { '/api': backend } },
  preview: { proxy: { '/api': backend } },
  test: { environment: 'node', include: ['src/**/*.test.ts'] },
})
