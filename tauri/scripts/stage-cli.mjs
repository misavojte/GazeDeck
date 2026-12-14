#!/usr/bin/env node
// tauri.bundle.conf.json `build.beforeBuildCommand` (`npm run bundle` only).
// Builds the `gazedeck` CLI from this tree and stages it where
// `bundle.externalBin` ("binaries/gazedeck") expects it, so the installer
// carries a CLI of the same commit as the GUI beside it (and beside the
// bundled libavcodec DLLs, which decode/backend/libav.rs finds there).
//
// That config's beforeBuildCommand copies the base one in tauri.conf.json
// (`npm run build`) and appends this script: JSON merge patch replaces the
// string whole, so an edit to the base command must be repeated there.
//
// Stale staged CLI is deleted before building: a failed build fails the
// bundle, never ships an older CLI. Cross-target bundles refused: the CLI
// would be built for the host but named for the target.

import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const tag = '[stage-cli]';
const here = path.dirname(fileURLToPath(import.meta.url)); // tauri/scripts
const tauriDir = path.resolve(here, '..');
const repoRoot = path.resolve(tauriDir, '..');

function fail(message) {
  console.error(`${tag} ${message}`);
  process.exit(1);
}

// Windows paths are case-insensitive: a main binary named `gazedeck` would
// be the same file as the sidecar, one overwriting the other on install.
for (const name of ['tauri.conf.json', 'tauri.windows.conf.json', 'tauri.bundle.conf.json', 'tauri.bundle.windows.conf.json']) {
  const file = path.join(tauriDir, name);
  if (!existsSync(file)) continue;
  const main = JSON.parse(readFileSync(file, 'utf8')).mainBinaryName;
  if (typeof main === 'string' && main.toLowerCase() === 'gazedeck') {
    fail(`${name} sets mainBinaryName "${main}": same file as the gazedeck CLI sidecar on Windows.`);
  }
}

const rustc = spawnSync('rustc', ['-vV'], { encoding: 'utf8' });
const host = rustc.status === 0 ? /^host: (\S+)$/m.exec(rustc.stdout)?.[1] : undefined;
if (!host) fail('`rustc -vV` printed no host triple.');

const target = process.env.TAURI_ENV_TARGET_TRIPLE || host;
if (target !== host) {
  fail(
    `bundle target ${target} differs from rustc -vV host ${host}: the staged CLI would be a ` +
      'host binary under the target name. Bundle on a machine of the target triple.'
  );
}

const ext = host.includes('windows') ? '.exe' : '';
const staged = path.join(tauriDir, 'binaries', `gazedeck-${host}${ext}`);
rmSync(staged, { force: true });

const release = process.env.TAURI_ENV_DEBUG !== 'true';
const cargo = process.env.CARGO || 'cargo';
const args = ['build', '-p', 'gazedeck-app', '--bin', 'gazedeck', '--message-format=json-render-diagnostics'];
if (release) args.push('--release');
console.log(`${tag} ${cargo} ${args.join(' ')}`);
const build = spawnSync(cargo, args, {
  cwd: repoRoot,
  encoding: 'utf8',
  stdio: ['ignore', 'pipe', 'inherit'],
  maxBuffer: 256 * 1024 * 1024,
});

let executable;
if (build.status === 0) {
  for (const line of build.stdout.split('\n')) {
    if (!line.startsWith('{')) continue;
    const msg = JSON.parse(line);
    if (msg.reason === 'compiler-artifact' && msg.target?.name === 'gazedeck' && msg.executable) {
      executable = msg.executable;
    }
  }
}
if (!executable) {
  fail(
    'cargo build of the gazedeck CLI failed ' +
      (build.error ? `(${build.error.message})` : `(exit ${build.status}, artifact missing)`) +
      '; nothing staged, bundle stopped.'
  );
}

mkdirSync(path.dirname(staged), { recursive: true });
copyFileSync(executable, staged);
console.log(`${tag} staged ${release ? 'release' : 'debug'} ${executable} -> ${staged}`);
