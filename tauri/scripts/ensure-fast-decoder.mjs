#!/usr/bin/env node
// Run by scripts/bundle.mjs before `tauri build`, so the fast libavcodec scene
// decoder (core/src/decode/libav.rs) is in ffmpeg/ when the build script
// checks tauri.bundle.windows.conf.json's `bundle.resources`.
//
// Windows and Linux ship libavcodec as the H.264 scene decoder; macOS
// never touches it — VideoToolbox is the shipping decoder there
// (decode/videotoolbox.rs) — so this is a deliberate no-op on macOS, not
// an oversight. Linux bundling isn't wired yet (no tauri.linux.conf.json
// resource entry exists to feed), so this only
// acts on Windows for now; extending REQUIRED below is only half the work
// without that resource entry too.

import { existsSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url)); // tauri/scripts
const desktopRoot = path.resolve(here, '..', '..');
const ffmpegDir = path.join(desktopRoot, 'ffmpeg');
const buildScript = path.join(desktopRoot, 'tools', 'ffmpeg-min', 'build.sh');

const REQUIRED = {
  win32: ['avcodec-63.dll', 'avutil-61.dll'],
};

const files = REQUIRED[process.platform];
if (!files) {
  console.log(
    `[ensure-fast-decoder] ${process.platform}: nothing to bundle here ` +
      '(VideoToolbox ships on macOS; Linux bundling is unwired).'
  );
  process.exit(0);
}

const missing = files.filter((f) => !existsSync(path.join(ffmpegDir, f)));
if (missing.length === 0) {
  console.log(`[ensure-fast-decoder] found ${files.join(', ')} in ${ffmpegDir}`);
  process.exit(0);
}

console.log(
  `[ensure-fast-decoder] missing ${missing.join(', ')} in ${ffmpegDir} — building via ` +
    'tools/ffmpeg-min/build.sh (needs MinGW-w64 gcc, GNU make and nasm on PATH; ~2 min)'
);

const result = spawnSync('bash', [buildScript], { cwd: desktopRoot, stdio: 'inherit' });

if (result.error || result.status !== 0) {
  console.error(
    '[ensure-fast-decoder] tools/ffmpeg-min/build.sh failed ' +
      (result.error ? `(${result.error.message})` : `(exit ${result.status})`) +
      `. The NSIS bundle needs ${files.join(' and ')} in ${ffmpegDir} — ` +
      'install the toolchain (MinGW-w64 gcc, GNU make, nasm on PATH, run from Git Bash or an ' +
      'MSYS2 shell) and re-run the build, or build the pair manually with ' +
      '`bash tools/ffmpeg-min/build.sh` first.'
  );
  process.exit(1);
}

const stillMissing = files.filter((f) => !existsSync(path.join(ffmpegDir, f)));
if (stillMissing.length > 0) {
  console.error(
    `[ensure-fast-decoder] build.sh exited 0 but ${stillMissing.join(', ')} still missing from ` +
      `${ffmpegDir} — refusing to silently package an openh264-only installer.`
  );
  process.exit(1);
}

console.log(`[ensure-fast-decoder] built ${files.join(', ')} — packaging will include the fast decoder.`);
