// Pixel compare of two screenshots, for INDEX.md's `changed` column. Node's
// zlib only: Chromium writes 8-bit, non-interlaced RGB(A) PNGs.
import zlib from "node:zlib";

/** Largest per-channel step that is not a change. Chromium's compositor
 *  anti-aliases rounded-corner arcs a few levels apart from run to run with
 *  layout identical (measured at most 3 of 255); a real change moves some
 *  pixel far more (a changed glyph: 167). */
export const AA_NOISE = 8;

export interface Pixels {
  width: number;
  height: number;
  channels: number;
  data: Uint8Array;
}

export function decodePng(buf: Uint8Array): Pixels {
  const b = Buffer.from(buf.buffer, buf.byteOffset, buf.byteLength);
  const idat: Buffer[] = [];
  let [width, height, channels] = [0, 0, 0];
  for (let pos = 8; pos < b.length; ) {
    const len = b.readUInt32BE(pos);
    const type = b.toString("latin1", pos + 4, pos + 8);
    const body = b.subarray(pos + 8, pos + 8 + len);
    if (type === "IHDR") {
      [width, height] = [body.readUInt32BE(0), body.readUInt32BE(4)];
      const [depth, colour, interlace] = [body[8], body[9], body[12]];
      channels = colour === 6 ? 4 : colour === 2 ? 3 : 0;
      if (depth !== 8 || !channels || interlace) throw new Error(`png: depth ${depth}, colour type ${colour}, interlace ${interlace} unsupported`);
    } else if (type === "IDAT") idat.push(body);
    else if (type === "IEND") break;
    pos += 12 + len;
  }
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const stride = width * channels;
  const data = new Uint8Array(height * stride);
  for (let y = 0; y < height; y++) {
    const filter = raw[y * (stride + 1)];
    const src = y * (stride + 1) + 1;
    const row = y * stride;
    for (let x = 0; x < stride; x++) {
      const a = x >= channels ? data[row + x - channels] : 0;
      const up = y ? data[row - stride + x] : 0;
      const c = x >= channels && y ? data[row - stride + x - channels] : 0;
      let p: number;
      if (filter === 0) p = 0;
      else if (filter === 1) p = a;
      else if (filter === 2) p = up;
      else if (filter === 3) p = (a + up) >> 1;
      else if (filter === 4) {
        const [pa, pb, pc] = [Math.abs(up - c), Math.abs(a - c), Math.abs(a + up - 2 * c)];
        p = pa <= pb && pa <= pc ? a : pb <= pc ? up : c;
      } else throw new Error(`png: filter ${filter} on row ${y}`);
      data[row + x] = (raw[src + x] + p) & 255;
    }
  }
  return { width, height, channels, data };
}

/** How `now` differs from `was` beyond anti-aliasing noise: null (no change),
 *  a size change, or the count and bounding box of pixels with any channel
 *  step > AA_NOISE. The count + box let a reader tell drift from a change
 *  without opening the PNG. */
export function pixelDiff(was: Pixels, now: Pixels): { size: string } | { px: number; x: number; y: number; w: number; h: number } | null {
  if (was.width !== now.width || was.height !== now.height) return { size: `${was.width}x${was.height} -> ${now.width}x${now.height}` };
  // RGBA against RGB (alpha dropped by the encoder): colour alone decides.
  const n = was.channels === now.channels ? was.channels : 3;
  let px = 0, x0 = was.width, y0 = was.height, x1 = -1, y1 = -1;
  for (let y = 0; y < was.height; y++) {
    for (let x = 0; x < was.width; x++) {
      const i = (y * was.width + x) * was.channels;
      const j = (y * now.width + x) * now.channels;
      for (let c = 0; c < n; c++) {
        if (Math.abs(was.data[i + c] - now.data[j + c]) <= AA_NOISE) continue;
        px++;
        if (x < x0) x0 = x;
        if (y < y0) y0 = y;
        if (x > x1) x1 = x;
        if (y > y1) y1 = y;
        break;
      }
    }
  }
  return px ? { px, x: x0, y: y0, w: x1 - x0 + 1, h: y1 - y0 + 1 } : null;
}
