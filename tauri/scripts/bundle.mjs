#!/usr/bin/env node
// `npm run bundle`: release installer, GUI + CLI. On Windows the bundled
// libavcodec DLLs must exist before `tauri build` compiles (its build script
// checks every resource path), so they are listed in a config only this
// script passes, and ensure-fast-decoder.mjs runs first. Plain `cargo build`
// and `tauri dev` never need them. Extra arguments go to `tauri build`.

import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const tauriDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const run = (cmd, args) => {
  const r = spawnSync(cmd, args, { cwd: tauriDir, stdio: 'inherit', shell: process.platform === 'win32' });
  if (r.error || r.status !== 0) process.exit(r.status ?? 1);
};

run('node', ['scripts/ensure-fast-decoder.mjs']);
const configs = ['tauri.bundle.conf.json'];
if (process.platform === 'win32') configs.push('tauri.bundle.windows.conf.json');
run('npx', ['tauri', 'build', ...configs.flatMap((c) => ['--config', c]), ...process.argv.slice(2)]);
