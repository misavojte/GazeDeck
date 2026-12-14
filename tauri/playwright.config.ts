// UI review harness: renders the real GUI in Playwright's bundled Chromium on
// every OS (Blink, the engine of Windows' WebView2; one browser, so screens
// compare across machines; `npx playwright install chromium` once per machine)
// against a mocked backend and writes screenshots, axe results and tab order
// to `ui-review/out/screens/` for review. `npm run ui:review`. Tests
// live in `ui-review/screens/`, one spec per screen group; `screens/gui.ts`
// drives the GUI and holds the shared test (it runs the mock check);
// `paint`, `geometry` and `canvas.ts` check colour, layout and the canvas.
// A reviewer's own run sets UI_REVIEW_SCREENS (see `ui-review/paths.ts`);
// its test artefacts then go beside it, not into the shared outputDir.
import os from "node:os";
import path from "node:path";
import { defineConfig } from "@playwright/test";

// Workers and timeouts follow the machine: each worker is a Chromium instance,
// ~0.35 GB (6.7 GB, 8 threads, 132 tests: 3 workers 3.8 min, 3.3 GB left free;
// 5 workers 2.8 min, 2.3 GB left). 8 workers there timed out 45-59 of 284
// tests; alone they pass. UI_REVIEW_WORKERS / UI_REVIEW_SLOW override.
const ramGb = os.totalmem() / 2 ** 30;
const workers = Number(process.env.UI_REVIEW_WORKERS) || Math.max(1, Math.min(8, os.cpus().length - 2, Math.floor((ramGb - 2) / 0.9)));
const slow = Number(process.env.UI_REVIEW_SLOW) || (ramGb < 12 ? 3 : 1);

// Each run starts its own Vite on its own port, never reuses one: a reused
// server dies when the run that started it ends, mid-test for the other run
// (ERR_CONNECTION_REFUSED). 1420 stays `tauri dev`'s. Workers inherit the
// runner's env, so they read the same port. 10000-29999: below both OSes'
// ephemeral ranges. Port taken: strictPort fails the run before any test.
process.env.UI_REVIEW_PORT ||= String(10000 + (process.pid % 20000));
const port = Number(process.env.UI_REVIEW_PORT);
// A caller that owns a dev server names it and the run starts none.
const ownedServer = process.env.UI_REVIEW_SERVER_URL || undefined;

export default defineConfig({
  testDir: "./ui-review",
  testMatch: "screens/*.spec.ts",
  outputDir: process.env.UI_REVIEW_SCREENS ? `../target/ui-review-${path.basename(process.env.UI_REVIEW_SCREENS)}` : "../target/ui-review",
  fullyParallel: true,
  workers,
  timeout: 30_000 * slow,
  expect: { timeout: 5_000 * slow },
  reporter: [["list"], ["./ui-review/unique-titles.ts"]],
  globalSetup: "./ui-review/setup.ts",
  globalTeardown: "./ui-review/teardown.ts",
  use: {
    baseURL: ownedServer ?? `http://localhost:${port}`,
    // Copy buttons write with navigator.clipboard; headless Chromium refuses
    // it unless granted (the app's WebView2 always allows it).
    permissions: ["clipboard-read", "clipboard-write"],
    viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 1,
    colorScheme: "light",
    contextOptions: { reducedMotion: "reduce" },
  },
  webServer: ownedServer
    ? undefined
    : {
        command: `npm run dev -- --port ${port} --strictPort`,
        url: `http://localhost:${port}`,
        reuseExistingServer: false,
        timeout: 120_000,
      },
});
