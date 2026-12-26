import { svelte } from '@sveltejs/vite-plugin-svelte'
import { defineConfig } from 'vite'

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ['**/src-tauri/**'] } },
  // WebView2 updates itself, so there is no need to support old browsers.
  build: { target: 'chrome120', chunkSizeWarningLimit: 1000 },
})
