<script lang="ts">
  import type { Snippet } from "svelte";
  import type { HTMLButtonAttributes } from "svelte/elements";
  import { TONE, type Tone } from "$lib/tone";

  // A button blocked by a state the operator must learn: stays in Tab order (native `disabled` drops it and hides
  // the reason in a hover-only title), does nothing on click, Enter or Space, and carries the reason as its description.
  // One blocked look at every site, children's own colours included, unchanged by hover or press: a site adds no
  // `aria-disabled:` classes (a base `hover:` could outrank them).
  let {
    reason,
    waiting = false,
    reasonClass,
    reasonTone,
    reasonTruncates = false,
    onclick,
    children,
    title,
    class: cls = "",
    "aria-describedby": describedBy,
    ...rest
  }: Omit<HTMLButtonAttributes, "disabled" | "onclick" | "type"> & {
    /** Non-null: blocked, and why. */
    reason: string | null;
    /** Blocked with no reason to give: the label says it (Restoring…, a spinner). */
    waiting?: boolean;
    /** Given: the reason shows under the button in this class; else screen readers only. */
    reasonClass?: string;
    /** Shown reason is a status (blocks the step): its text tone. */
    reasonTone?: Tone;
    /** `reasonClass` cuts the reason to one line: its full text on hover. Else no title: it would repeat what shows. */
    reasonTruncates?: boolean;
    onclick: (e: MouseEvent) => void;
    children: Snippet;
  } = $props();

  const id = $props.id();
  let blocked = $derived(reason !== null || waiting);
</script>

<button
  type="button"
  {...rest}
  aria-disabled={blocked ? "true" : undefined}
  aria-describedby={[reason !== null ? `${id}-reason` : undefined, describedBy].filter(Boolean).join(" ") || undefined}
  title={reason ?? title}
  class="{cls} aria-disabled:cursor-not-allowed aria-disabled:opacity-100 aria-disabled:shadow-none
    aria-disabled:border-slate-200 aria-disabled:bg-slate-100 aria-disabled:text-slate-600 aria-disabled:**:text-slate-600
    aria-disabled:hover:border-slate-200 aria-disabled:hover:bg-slate-100 aria-disabled:hover:text-slate-600 aria-disabled:hover:shadow-none
    aria-disabled:active:scale-100"
  onclick={(e) => {
    if (!blocked) onclick(e);
  }}
>
  {@render children()}
</button>
{#if reason !== null}
  <span
    id="{id}-reason"
    class={reasonClass ? `${reasonClass} ${reasonTone ? TONE.text[reasonTone] : ""}` : "sr-only"}
    data-tone={reasonClass && reasonTone ? reasonTone : undefined}
    data-tone-role={reasonClass && reasonTone ? "text" : undefined}
    title={reasonTruncates ? reason : undefined}
  >{reason}</span>
{/if}
