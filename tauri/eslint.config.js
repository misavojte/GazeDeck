// ESLint here does one job: find unused imports, which `npm run fix` removes.
// Types and unused variables
// are svelte-check's (`noUnusedLocals` in tsconfig.json); unused exports, files
// and dependencies are knip's (knip.json).
import svelte from "eslint-plugin-svelte";
import ts from "typescript-eslint";
import unusedImports from "eslint-plugin-unused-imports";
import svelteConfig from "./svelte.config.js";

export default [
  { ignores: [".svelte-kit/", "build/", "gen/", "node_modules/", "src/"] },
  ...svelte.configs.base,
  { files: ["**/*.ts"], languageOptions: { parser: ts.parser } },
  // api.ts holds invoke wrappers only: wire types are generated into types.ts, so a re-added mirror fails lint.
  {
    files: ["app/lib/api.ts"],
    rules: {
      "no-restricted-syntax": [
        "error",
        {
          selector: "TSInterfaceDeclaration, TSTypeAliasDeclaration, TSEnumDeclaration, ExportNamedDeclaration[exportKind='type']",
          message:
            "api.ts holds invoke wrappers only: wire types are generated into types.ts (tauri/src/app/ts_export/); a GUI type lives in the module that builds it.",
        },
      ],
    },
  },
  // listen comes from api.ts: listenEvent is typed from the Rust event payloads.
  {
    files: ["app/**/*.{ts,svelte}"],
    ignores: ["app/lib/api.ts"],
    rules: {
      "no-restricted-imports": [
        "error",
        {
          paths: [
            {
              name: "@tauri-apps/api/event",
              importNames: ["listen"],
              message: "listen from api.ts: listenEvent is typed from the Rust event payloads",
            },
          ],
        },
      ],
    },
  },
  // A spec takes test and expect from ./gui, whose test runs the mock backend's
  // unknown-command check after every test. "default" closes the
  // `import base from "@playwright/test"` way round it.
  {
    files: ["ui-review/screens/**/*.ts"],
    ignores: ["ui-review/screens/gui.ts"],
    rules: {
      "no-restricted-imports": [
        "error",
        {
          paths: [
            {
              name: "@playwright/test",
              importNames: ["test", "expect", "default"],
              message: "import test and expect from ./gui: its test runs the mock backend's unknown-command check",
            },
          ],
        },
      ],
    },
  },
  {
    files: ["**/*.svelte", "**/*.svelte.ts"],
    languageOptions: { parserOptions: { parser: ts.parser, svelteConfig, extraFileExtensions: [".svelte"] } },
  },
  {
    plugins: { "unused-imports": unusedImports },
    linterOptions: { reportUnusedDisableDirectives: "off" },
    rules: { "unused-imports/no-unused-imports": "error" },
  },
];
