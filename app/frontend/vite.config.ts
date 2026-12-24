import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// In local development the API runs on app/backend/local_server.py (port 8787).
const LOCAL_API = 'http://127.0.0.1:8787'

export default defineConfig({
  plugins: [react()],
  server: {
    port: 5173,
    strictPort: true,
    proxy: { '/api': LOCAL_API, '/local-upload': LOCAL_API, '/local-download': LOCAL_API },
  },
  build: { outDir: 'dist', sourcemap: false },
})
