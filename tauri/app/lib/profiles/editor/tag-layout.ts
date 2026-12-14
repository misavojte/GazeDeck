// Tag layout geometry: pure functions, no runes.

/** The generator's tag count. "3L" leaves bottom right free, "3R" bottom left. */
export type GenTagCount = "3L" | "3R" | "4" | "6" | "8";

/** Generator positions in mm from the surface top left; `[]` when size and margin leave no room. Shared by fit check and generator. */
export function genPositions(
  count: GenTagCount,
  mx: number,
  my: number,
  s: number,
  w: number,
  h: number,
): [number, number][] {
  if (mx * 2 + s > w || my * 2 + s > h) return [];
  const mid_x = (w - s) / 2;
  const mid_y = (h - s) / 2;
  const positions: [number, number][] = [];
  if (count === "3L")
    positions.push([mx, my], [w - mx - s, my], [mx, h - my - s]);
  else if (count === "3R")
    positions.push([mx, my], [w - mx - s, my], [w - mx - s, h - my - s]);
  else if (count === "4")
    positions.push(
      [mx, my],
      [w - mx - s, my],
      [w - mx - s, h - my - s],
      [mx, h - my - s],
    );
  else if (count === "6") {
    // Extra pair on the longer edges (square: top/bottom).
    const horizontal = w >= h;
    if (horizontal)
      positions.push(
        [mx, my],
        [mid_x, my],
        [w - mx - s, my],
        [mx, h - my - s],
        [mid_x, h - my - s],
        [w - mx - s, h - my - s],
      );
    else
      positions.push(
        [mx, my],
        [w - mx - s, my],
        [mx, mid_y],
        [w - mx - s, mid_y],
        [mx, h - my - s],
        [w - mx - s, h - my - s],
      );
  } else if (count === "8")
    positions.push(
      [mx, my],
      [mid_x, my],
      [w - mx - s, my],
      [w - mx - s, mid_y],
      [w - mx - s, h - my - s],
      [mid_x, h - my - s],
      [mx, h - my - s],
      [mx, mid_y],
    );
  return positions;
}

/** Pairwise: tags whose quiet zones intersect read as one blob and register neither (a `2 * margin + size` check misses
 *  same-edge overlap). Quiet zone = one module (1/8 of the side), counted as part of the tag. */
export function tagsOverlap(positions: [number, number][], size: number): boolean {
  const quiet = size / 8;
  const side = size + quiet * 2;
  for (let i = 0; i < positions.length; i++) {
    for (let j = i + 1; j < positions.length; j++) {
      const ax = positions[i][0] - quiet, ay = positions[i][1] - quiet;
      const bx = positions[j][0] - quiet, by = positions[j][1] - quiet;
      if (ax < bx + side && bx < ax + side && ay < by + side && by < ay + side) {
        return true;
      }
    }
  }
  return false;
}

/** The four corners `[TL, TR, BR, BL]` of a square tag at (x, y), side s. */
export function tagCorners(x: number, y: number, s: number): [number, number][] {
  return [
    [x, y],
    [x + s, y],
    [x + s, y + s],
    [x, y + s],
  ];
}

export type Corner = [number, number] | { x: number; y: number };

export function px(p: Corner): number {
  return (p as { x?: number }).x ?? (p as [number, number])[0] ?? 0;
}
export function py(p: Corner): number {
  return (p as { y?: number }).y ?? (p as [number, number])[1] ?? 0;
}

/** To 0.1 mm without trailing zeros (12.5 must not read 13). */
export function mm(v: number): string {
  return String(Math.round(v * 10) / 10);
}

/** Common aspect ratio, else "w.ww:1". */
export function aspectLabel(w: number, h: number): string {
  if (w <= 0 || h <= 0) return "-";
  const r = w / h;
  const named: [number, string][] = [
    [21 / 9, "21:9"],
    [16 / 9, "16:9"],
    [16 / 10, "16:10"],
    [3 / 2, "3:2"],
    [4 / 3, "4:3"],
    [1, "1:1"],
  ];
  for (const [target, label] of named) {
    if (Math.abs(r - target) / target < 0.01) return label;
  }
  return `${r.toFixed(2)}:1`;
}
