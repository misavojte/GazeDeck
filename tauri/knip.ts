// knip finds unused exports, files and dependencies; `npm run fix` removes the
// unused `export` keywords and dependencies.
import type { KnipConfig } from "knip";

// knip's own `.svelte` reader sees import lines only, so a member called through
// `import * as api` counted as unused. It gets each file's script blocks whole.
// A namespace member used only in markup would still be missed; none is.
const scriptBlocks = (text: string) =>
  [...text.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/g)].map((m) => m[1]).join("\n");

const config: KnipConfig = {
  entry: ["app/routes/**/+*.{ts,svelte}", "app/app.d.ts", "ui-review/*.ts", "ui-review/screens/*.spec.ts"],
  project: ["app/**/*.{ts,svelte}", "ui-review/**/*.ts"],
  // An export also used in its own file is an API choice, not dead code.
  ignoreExportsUsedInFile: true,
  // Imported from app.css (`@import "tailwindcss"`), which knip does not read.
  ignoreDependencies: ["tailwindcss"],
  // Generated from the Rust signatures (tauri/src/app/ts_export/): every command wrapper is exported whether or not the GUI calls it yet.
  ignore: ["app/lib/api.ts"],
  compilers: { svelte: scriptBlocks },
};

export default config;
