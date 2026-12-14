<script lang="ts">
  // Aspect-preserved SVG of a surface and its tag layout. The viewBox grows to include tag corners outside the surface
  // (tags may sit anywhere around it), so every tag is shown; all share one styling, inside or outside.

  import type { Surface } from "$lib/types";

  let { surface }: { surface: Surface | null | undefined } = $props();

  function px(p: any): number {
    return p?.x ?? p?.[0] ?? 0;
  }
  function py(p: any): number {
    return p?.y ?? p?.[1] ?? 0;
  }

  let tags = $derived(surface ? Object.entries(surface.tag_layouts) : []);
  let targets = $derived(surface?.validation_targets ?? []);
  let widthMm = $derived(surface?.width_mm ?? 0);
  let heightMm = $derived(surface?.height_mm ?? 0);
  let maxDim = $derived(Math.max(widthMm, heightMm));

  // Surface plate plus every tag corner, padded so corner-aligned strokes are not clipped.
  let bbox = $derived.by(() => {
    if (widthMm <= 0 || heightMm <= 0) return null;
    let minX = 0,
      minY = 0,
      maxX = widthMm,
      maxY = heightMm;
    if (surface) {
      for (const corners of Object.values(surface.tag_layouts)) {
        for (const c of corners as any[]) {
          const x = px(c);
          const y = py(c);
          if (x < minX) minX = x;
          if (y < minY) minY = y;
          if (x > maxX) maxX = x;
          if (y > maxY) maxY = y;
        }
      }
    }
    const pad = Math.max(widthMm, heightMm) * 0.03;
    return {
      x: minX - pad,
      y: minY - pad,
      w: maxX - minX + pad * 2,
      h: maxY - minY + pad * 2,
    };
  });

</script>

{#if surface && widthMm > 0 && heightMm > 0 && bbox}
  <div class="relative w-full h-full p-6 flex items-center justify-center">
    <svg
      viewBox="{bbox.x} {bbox.y} {bbox.w} {bbox.h}"
      preserveAspectRatio="xMidYMid meet"
      class="w-full h-full overflow-visible"
    >
      <rect
        x="0"
        y="0"
        width={widthMm}
        height={heightMm}
        fill="white"
        stroke="#fb923c"
        stroke-opacity="0.5"
        stroke-width="1"
        vector-effect="non-scaling-stroke"
      />
      <!-- Origin of every position the editor asks for: the surface's top left, mm. -->
      <text
        x="0"
        y={-maxDim * 0.008}
        font-family="ui-monospace, SFMono-Regular, Menlo, monospace"
        font-size={maxDim * 0.026}
        fill="#94a3b8">0, 0</text
      >

      {#each tags as [id, corners]}
        {@const tlx = px(corners[0])}
        {@const tly = py(corners[0])}
        {@const brx = px(corners[2])}
        {@const bry = py(corners[2])}
        {@const w = Math.max(0, brx - tlx)}
        {@const h = Math.max(0, bry - tly)}
        <g>
          <rect
            x={tlx}
            y={tly}
            width={w}
            height={h}
            fill="rgb(16 185 129 / 0.12)"
            stroke="rgb(16 185 129 / 0.6)"
            stroke-width="1.5"
            vector-effect="non-scaling-stroke"
          />
          <text
            x={tlx + w / 2}
            y={tly + h / 2}
            font-family="ui-monospace, SFMono-Regular, Menlo, monospace"
            font-size={Math.min(w, h) * 0.45}
            font-weight="600"
            text-anchor="middle"
            dominant-baseline="central"
            fill="#047857">{id}</text
          >
        </g>
      {/each}

      {#each targets as t (t.label)}
        {@const cx = t.x_norm * widthMm}
        {@const cy = t.y_norm * heightMm}
        <g>
          <circle
            {cx}
            {cy}
            r={maxDim * 0.012}
            fill="#fb923c"
            stroke="#c2410c"
            stroke-width="1"
            vector-effect="non-scaling-stroke"
          />
          <text
            x={cx}
            y={cy - maxDim * 0.022}
            font-family="ui-monospace, SFMono-Regular, Menlo, monospace"
            font-size={maxDim * 0.026}
            font-weight="600"
            text-anchor="middle"
            fill="#9a3412">{t.label}</text
          >
        </g>
      {/each}
    </svg>

    <span
      class="absolute top-1 left-2 text-[10px] text-slate-600 font-mono pointer-events-none"
    >
      {widthMm.toFixed(1)} × {heightMm.toFixed(1)} mm
    </span>

    {#if tags.length === 0}
      <span
        class="absolute text-[11px] text-slate-400 font-mono pointer-events-none"
      >
        No tags placed yet
      </span>
    {/if}
  </div>
{:else}
  <div
    class="w-full h-full flex items-center justify-center text-[11px] text-slate-400"
  >
    Set surface dimensions to see preview
  </div>
{/if}
