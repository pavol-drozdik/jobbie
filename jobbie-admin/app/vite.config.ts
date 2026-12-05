import { defineConfig } from 'vite'
import vue from '@vitejs/plugin-vue'
import tailwindcss from '@tailwindcss/vite'

export default defineConfig({
  plugins: [vue(), tailwindcss()],
  base: './',
  server: {
    // Tauri dev loads http://127.0.0.1:5199; plain `localhost` binds to ::1 on Windows.
    host: '127.0.0.1',
    port: 5199,
    strictPort: true,
  },
})
