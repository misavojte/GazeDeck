/**
 * Overlay geometry for `FrameRenderer` (`frame-renderer.ts`): SDF quads drawn in the same pass as the video frame (no
 * Canvas 2D, no layer compositing).
 *
 * SDF shapes: SOLID (0), CIRCLE (1), RING (2), GRADIENT (3, alpha fades centre to edge), TEXT (4, digit-only atlas).
 *
 * Axis-aligned primitives (`solid`, `circle`, `ring`, `gradient`, `border`, `hline`, `vline`, `digits`) take canvas CSS
 * pixels. The free ones (`segment`, `quadOutlineFrame`, `quadFillFrame`, `polylineFrame`) draw the rotated, lens-bowed
 * registered surface as rotated quads, `SOLID` only (the other SDFs assume a square). `*Frame` primitives read wire
 * coordinates in detection-frame pixels via `setFrameTransform` (set once per frame: no temp arrays on a path rebuilt
 * every rAF tick). A `null` wire point breaks the line: a lens-refused point must not draw as a straight edge.
 *
 * `letterbox` is the single source of truth for where the video quad lands (renderer scale uniform and `LiveCanvas`
 * overlay transform): an overlay is only as correct as its agreement with that rect.
 *
 * `MAX_OVERLAY_VERTS` sizes both the CPU and the GPU buffer; `room()` counts overflow into `OverlayBuilder.dropped`.
 */

// ── Shape constants ─────────────────────────────────────────────────────────

const SOLID = 0;
const CIRCLE = 1;
const RING = 2;
const GRADIENT = 3;
const TEXT = 4;


export const FPV = 10; // floats per vertex (pos2 + uv2 + color4 + shape1 + pad1)

/** Overlay vertex ceiling for both the CPU and GPU buffer (one number: raising one alone makes `draw()` read past the
 *  upload). 16 384 verts = 640 KiB, headroom ~190 tags; 4096 ran out near 48 tags (outline, measured and expected quad per tag). */
export const MAX_OVERLAY_VERTS = 16384;

/** Dashes per segment before the period is stretched instead (bounds a dashed outline's vertex cost; see `dashedSegment`). */
const MAX_DASHES = 8;

/** `object-fit: contain` rect for a `texW x texH` image in a `w x h` box; unit-agnostic (device px in the renderer, CSS px in `LiveCanvas`). */
export function letterbox(
    texW: number, texH: number, w: number, h: number,
): { x: number; y: number; w: number; h: number } {
    const ta = texW / texH, ca = w / h;
    if (ta > ca) {
        const dh = w / ta;
        return { x: 0, y: (h - dh) / 2, w, h: dh };
    }
    const dw = h * ta;
    return { x: (w - dw) / 2, y: 0, w: dw, h };
}

export class OverlayBuilder {
    private buf: Float32Array;
    private off = 0;
    /** Canvas CSS-pixel width/height, set before building geometry. */
    w = 1; h = 1;

    /** Vertices dropped for want of buffer space; non-zero = geometry outgrew `MAX_OVERLAY_VERTS`. Counted because
     *  overflow is otherwise silent (`subarray` clamps, so `draw()` would read vertices never uploaded). */
    dropped = 0;

    // Frame-pixel -> canvas-pixel transform, set once per frame by `setFrameTransform`, so `*Frame` primitives take wire coordinates directly.
    private tox = 0; private toy = 0; private tkx = 1; private tky = 1;

    constructor(maxVerts = MAX_OVERLAY_VERTS) { this.buf = new Float32Array(maxVerts * FPV); }
    clear() { this.off = 0; }
    get vertexCount() { return this.off / FPV; }
    get data() { return this.buf.subarray(0, this.off); }

    /** `(ox, oy)` = drawn video rect origin, `(kx, ky)` = canvas px per frame px. */
    setFrameTransform(ox: number, oy: number, kx: number, ky: number) {
        this.tox = ox; this.toy = oy; this.tkx = kx; this.tky = ky;
    }
    frameX(u: number) { return this.tox + u * this.tkx; }
    frameY(v: number) { return this.toy + v * this.tky; }

    /** Counts the shortfall if full. Checked per primitive, not per vertex. */
    private room(verts: number): boolean {
        if (this.off + verts * FPV <= this.buf.length) return true;
        this.dropped += verts;
        return false;
    }

    // ── primitives ──────────────────────────────────────────────────────

    /** Coordinates in CSS pixels. */
    solid(x: number, y: number, w: number, h: number,
          r: number, g: number, b: number, a: number) {
        this.q(x, y, w, h, 0,0,1,1, r,g,b,a, SOLID);
    }

    circle(cx: number, cy: number, rad: number,
           r: number, g: number, b: number, a: number) {
        this.q(cx-rad, cy-rad, rad*2, rad*2, 0,0,1,1, r,g,b,a, CIRCLE);
    }

    ring(cx: number, cy: number, rad: number,
         r: number, g: number, b: number, a: number) {
        this.q(cx-rad, cy-rad, rad*2, rad*2, 0,0,1,1, r,g,b,a, RING);
    }

    gradient(cx: number, cy: number, rad: number,
             r: number, g: number, b: number, a: number) {
        this.q(cx-rad, cy-rad, rad*2, rad*2, 0,0,1,1, r,g,b,a, GRADIENT);
    }

    border(x: number, y: number, w: number, h: number, lw: number,
           r: number, g: number, b: number, a: number) {
        this.solid(x, y, w, lw, r,g,b,a);
        this.solid(x, y+h-lw, w, lw, r,g,b,a);
        this.solid(x, y+lw, lw, h-2*lw, r,g,b,a);
        this.solid(x+w-lw, y+lw, lw, h-2*lw, r,g,b,a);
    }

    hline(x: number, y: number, len: number, t: number,
          r: number, g: number, b: number, a: number) {
        this.solid(x, y - t/2, len, t, r,g,b,a);
    }
    vline(x: number, y: number, len: number, t: number,
          r: number, g: number, b: number, a: number) {
        this.solid(x - t/2, y, t, len, r,g,b,a);
    }

    digits(str: string, cx: number, cy: number, size: number,
           r: number, g: number, b: number, a: number) {
        const cw = size * 0.65;
        let x = cx - (str.length * cw) / 2;
        const y = cy - size / 2;
        for (const ch of str) {
            const d = ch.charCodeAt(0) - 48;
            if (d >= 0 && d <= 9) {
                this.q(x, y, cw, size, d/10, 0, (d+1)/10, 1, r,g,b,a, TEXT);
            }
            x += cw;
        }
    }

    // ── internal ────────────────────────────────────────────────────────

    private xc(px: number) { return (px / this.w) * 2 - 1; }
    private yc(py: number) { return 1 - (py / this.h) * 2; }

    private q(x: number, y: number, w: number, h: number,
              u0: number, v0: number, u1: number, v1: number,
              r: number, g: number, b: number, a: number, shape: number) {
        if (!this.room(6)) return;
        const x0 = this.xc(x), y0 = this.yc(y);
        const x1 = this.xc(x+w), y1 = this.yc(y+h);
        this.v(x0,y0, u0,v0, r,g,b,a, shape);
        this.v(x1,y0, u1,v0, r,g,b,a, shape);
        this.v(x0,y1, u0,v1, r,g,b,a, shape);
        this.v(x0,y1, u0,v1, r,g,b,a, shape);
        this.v(x1,y0, u1,v0, r,g,b,a, shape);
        this.v(x1,y1, u1,v1, r,g,b,a, shape);
    }

    /** Canvas-space corners `[TL, TR, BR, BL]`; vertex order and uv as `q`. `CIRCLE`/`RING`/`GRADIENT` are meaningless here (SDF assumes a square). */
    private quad4(
        ax: number, ay: number, bx: number, by: number,
        cx: number, cy: number, dx: number, dy: number,
        r: number, g: number, b: number, a: number, shape: number,
    ) {
        if (!this.room(6)) return;
        const x0 = this.xc(ax), y0 = this.yc(ay);
        const x1 = this.xc(bx), y1 = this.yc(by);
        const x2 = this.xc(cx), y2 = this.yc(cy);
        const x3 = this.xc(dx), y3 = this.yc(dy);
        // TL, TR, BL / BL, TR, BR, as `q`.
        this.v(x0, y0, 0, 0, r, g, b, a, shape);
        this.v(x1, y1, 1, 0, r, g, b, a, shape);
        this.v(x3, y3, 0, 1, r, g, b, a, shape);
        this.v(x3, y3, 0, 1, r, g, b, a, shape);
        this.v(x1, y1, 1, 0, r, g, b, a, shape);
        this.v(x2, y2, 1, 1, r, g, b, a, shape);
    }

    /** `t` px wide. No round joins: on a 16-segment edge the notch is about 0.02 px at `t = 2`, and joins would double the quads. */
    segment(x0: number, y0: number, x1: number, y1: number, t: number,
            r: number, g: number, b: number, a: number) {
        const dx = x1 - x0, dy = y1 - y0;
        const len = Math.hypot(dx, dy);
        // `!(len > eps)` also rejects NaN, which a bad wire point becomes.
        if (!(len > 1e-6)) return;
        const hx = (-dy / len) * t / 2, hy = (dx / len) * t / 2;
        this.quad4(
            x0 + hx, y0 + hy, x1 + hx, y1 + hy,
            x1 - hx, y1 - hy, x0 - hx, y0 - hy,
            r, g, b, a, SOLID,
        );
    }

    /** `dash` px on, `dash` px off. Dotted means **derived** (pose-placed geometry); solid means measured pixels.
     *  The period widens past `MAX_DASHES` quads per segment so a surface filling the frame cannot eat the vertex budget. */
    dashedSegment(x0: number, y0: number, x1: number, y1: number, t: number,
                  dash: number, r: number, g: number, b: number, a: number) {
        const dx = x1 - x0, dy = y1 - y0;
        const len = Math.hypot(dx, dy);
        if (!(len > 1e-6)) return;
        const period = Math.max(dash * 2, len / MAX_DASHES);
        const ux = dx / len, uy = dy / len;
        for (let s = 0; s < len; s += period) {
            const e = Math.min(s + period / 2, len);
            this.segment(x0 + ux * s, y0 + uy * s, x0 + ux * e, y0 + uy * e, t, r, g, b, a);
        }
    }

    /** Frame-space corners `[TL,TR,BR,BL]`; a `null` corner drops its two edges. `dash` 0 = solid, else dash length in canvas px. */
    quadOutlineFrame(c: readonly (readonly [number, number] | null)[], t: number,
                     r: number, g: number, b: number, a: number, dash = 0) {
        for (let i = 0; i < 4; i++) {
            const p = c[i], q = c[(i + 1) & 3];
            if (!p || !q) continue;
            const ax = this.frameX(p[0]), ay = this.frameY(p[1]);
            const bx = this.frameX(q[0]), by = this.frameY(q[1]);
            if (dash > 0) this.dashedSegment(ax, ay, bx, by, t, dash, r, g, b, a);
            else this.segment(ax, ay, bx, by, t, r, g, b, a);
        }
    }

    /** Frame-space corners; skipped unless all four projected (a three-cornered fill is a shape that is not there). */
    quadFillFrame(c: readonly (readonly [number, number] | null)[],
                  r: number, g: number, b: number, a: number) {
        const p0 = c[0], p1 = c[1], p2 = c[2], p3 = c[3];
        if (!p0 || !p1 || !p2 || !p3) return;
        this.quad4(
            this.frameX(p0[0]), this.frameY(p0[1]),
            this.frameX(p1[0]), this.frameY(p1[1]),
            this.frameX(p2[0]), this.frameY(p2[1]),
            this.frameX(p3[0]), this.frameY(p3[1]),
            r, g, b, a, SOLID,
        );
    }

    /** `count` frame-space points from `from`, any may be `null` (a segment with a missing endpoint is skipped, not drawn straight across the
     *  gap). Reads the wire array in place: no slicing or `.map` per rAF tick. */
    polylineFrame(pts: readonly (readonly [number, number] | null)[],
                  from: number, count: number, closed: boolean, t: number,
                  r: number, g: number, b: number, a: number, dash = 0) {
        const last = closed ? count : count - 1;
        for (let i = 0; i < last; i++) {
            const p = pts[from + i];
            const q = pts[from + ((i + 1) % count)];
            if (!p || !q) continue;
            const ax = this.frameX(p[0]), ay = this.frameY(p[1]);
            const bx = this.frameX(q[0]), by = this.frameY(q[1]);
            if (dash > 0) this.dashedSegment(ax, ay, bx, by, t, dash, r, g, b, a);
            else this.segment(ax, ay, bx, by, t, r, g, b, a);
        }
    }

    private v(x: number, y: number, u: number, v: number,
              r: number, g: number, b: number, a: number, s: number) {
        const i = this.off;
        this.buf[i]=x; this.buf[i+1]=y;
        this.buf[i+2]=u; this.buf[i+3]=v;
        this.buf[i+4]=r; this.buf[i+5]=g; this.buf[i+6]=b; this.buf[i+7]=a;
        this.buf[i+8]=s; this.buf[i+9]=0;
        this.off += FPV;
    }
}

// ── Font atlas (digits 0–9 only) ───────────────────────────────────────────

/** Digit atlas as one R8 plane, uploaded as the renderer's font texture. */
export function fontAtlasR8(): { data: Uint8Array; w: number; h: number } {
    const cellW = 12, cellH = 16, cols = 10;
    const w = cellW * cols, h = cellH;

    const cv = document.createElement('canvas');
    cv.width = w; cv.height = h;
    const c = cv.getContext('2d')!;
    c.fillStyle = '#000'; c.fillRect(0, 0, w, h);
    c.font = '14px monospace';
    c.fillStyle = '#fff';
    c.textBaseline = 'top';
    c.textAlign = 'center';
    for (let i = 0; i < 10; i++) c.fillText(String(i), i * cellW + cellW / 2, 1);

    const id = c.getImageData(0, 0, w, h);
    const data = new Uint8Array(w * h);
    for (let i = 0; i < data.length; i++) data[i] = id.data[i * 4];
    return { data, w, h };
}
