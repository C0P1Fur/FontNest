import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import { viteStaticCopy } from 'vite-plugin-static-copy'

// Tauri 期望一个固定端口的 dev server；它自己会接管窗口，所以不清屏。
export default defineConfig({
  plugins: [
    react(),
    viteStaticCopy({
      targets: [
        ...[
          'node_modules/tesseract.js/dist/worker.min.js',
          'node_modules/tesseract.js-core/*-lstm.wasm.js',
          'node_modules/@tesseract.js-data/eng/4.0.0_best_int/eng.traineddata.gz',
          'node_modules/@tesseract.js-data/chi_sim/4.0.0_best_int/chi_sim.traineddata.gz',
        ].map((src) => ({ src, dest: 'ocr', rename: { stripBase: true as const } })),
        {
          src: 'node_modules/tesseract.js-core/LICENSE',
          dest: 'ocr',
          rename: { stripBase: true, name: 'LICENSE-tesseract-core.txt' },
        },
        {
          src: 'node_modules/tesseract.js/LICENSE.md',
          dest: 'ocr',
          rename: { stripBase: true, name: 'LICENSE-tesseract-js.txt' },
        },
      ],
    }),
  ],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      // Rust 侧改动由 cargo watch 管，Vite 不必跟着重启
      ignored: ['**/src-tauri/**'],
    },
  },
  build: {
    target: 'es2022',
    // 桌面应用不需要为老浏览器降级
    sourcemap: false,
  },
})
