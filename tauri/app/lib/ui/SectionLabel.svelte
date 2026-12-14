<script lang="ts">
  // The one section label look (small caps line above a section or field). Neutral chrome, not a tone. slate-600:
  // slate-500 reads 4.34:1 on the editor's slate-100 preview aside.
  import type { Snippet } from "svelte";
  import type { HTMLAttributes } from "svelte/elements";

  // `as` keeps each site's element: a heading stays in the outline, a `label` labels its field, a `span` sits inside a
  // wrapping label (the wrapper itself never takes this look: its input would inherit it). `class` places and lays out
  // only; display too (no base display, so a site's `flex` never races a base `block`).
  let {
    as = "h2",
    class: cls = "",
    children,
    ...rest
  }: {
    as?: "h2" | "h3" | "h4" | "label" | "div" | "p" | "span";
    class?: string;
    for?: string;
    children: Snippet;
  } & Omit<HTMLAttributes<HTMLElement>, "class" | "children" | "style"> = $props();
</script>

<svelte:element
  this={as}
  {...rest}
  data-section-label
  class="text-[11px] font-semibold uppercase tracking-wider text-slate-600 select-none {cls}"
>{@render children()}</svelte:element>
