/// <reference types="vitest/config" />
import { fileURLToPath } from 'node:url';

import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';
import Icons from 'unplugin-icons/vite';
import { defineConfig, searchForWorkspaceRoot } from 'vite';

import { generate, SOURCES } from './scripts/catalogs.mjs';

// The page's text catalogs (`scripts/catalogs.mjs`), before anything imports them, and again in the dev server when a
// source or one of the UI's catalogs changes (only a change is written).
generate();
const catalogs = {
  name: 'jq-catalogs',
  configureServer(server) {
    for (const { path } of SOURCES) server.watcher.add(path);
    const again = (file) => {
      if (/\.(ts|svelte|txt)$/.test(file)) generate();
    };
    server.watcher.on('change', again);
    server.watcher.on('add', again);
  },
};

// The web remote's page, which the program's remote server serves to browsers on other devices
// (`crates/jq-backend/src/remote/server.rs`). A development build of the program takes it from this dev server.
export default defineConfig({
  plugins: [catalogs, tailwindcss(), Icons({ compiler: 'svelte' }), svelte()],
  clearScreen: false,
  // The fixed port the program asks in a development build (`DEV_SERVER_PORT`).
  // The page uses the program's fonts (`crates/jq-app/fonts`, from `styles.css`), outside this folder.
  server: {
    port: 1420,
    strictPort: true,
    host: '127.0.0.1',
    fs: { allow: [searchForWorkspaceRoot(process.cwd()), '../crates/jq-app/fonts'] },
  },
  build: { target: 'es2022' },
  // Svelte's browser build, so components can be mounted in tests (jsdom).
  resolve: {
    alias: { $lib: fileURLToPath(new URL('./src/lib', import.meta.url)) },
    conditions: process.env.VITEST ? ['browser'] : undefined,
  },
  test: {
    environment: 'jsdom',
    // Puts the fake backend in place (`src/test/backend.ts`); tests run in English, whatever the system language is.
    setupFiles: ['src/lib/test-setup.ts'],
    // Component tests click through whole dialogs; instrumented for coverage and run side by side, some take over
    // the default 5 s.
    testTimeout: 30_000,
    coverage: {
      provider: 'v8',
      include: ['src/**/*.{ts,svelte}'],
      // shadcn-svelte components, the generated language catalogs and the test helpers themselves.
      exclude: ['src/lib/components/ui/**', 'src/lib/i18n/{en,de}.ts', 'src/test/**', 'src/**/*.test.ts', '**/*.d.ts'],
      reporter: ['text-summary', 'html'],
    },
  },
});
