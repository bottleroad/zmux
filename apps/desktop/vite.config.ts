import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// Tauri expects the dev server on port 1420 (see src-tauri/tauri.conf.json).
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
  },
  build: {
    outDir: 'dist',
  },
})
