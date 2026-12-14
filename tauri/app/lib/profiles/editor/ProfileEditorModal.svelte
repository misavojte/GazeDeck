<script lang="ts">
  import SectionLabel from "$lib/ui/SectionLabel.svelte";
  import { tick, untrack } from "svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { SELECTED, TONE } from "$lib/tone";
  import SurfacePreview from "$lib/profiles/SurfacePreview.svelte";
  import Modal from "$lib/ui/Modal.svelte";
  import ModalHeader from "$lib/ui/ModalHeader.svelte";
  import { ProfileWizard } from "./wizard.svelte";
  import NameStep from "./NameStep.svelte";
  import SurfacesStep from "./SurfacesStep.svelte";
  import TagsStep from "./TagsStep.svelte";
  import TargetsStep from "./TargetsStep.svelte";
  import DetectionStep from "./DetectionStep.svelte";
  import BroadcastStep from "./BroadcastStep.svelte";

  // Six-step wizard for a new or duplicated profile, one step at a time. Mounted once per app run
  // (routes/+layout.svelte), so the wizard lives as long as the app: not per open, not per step.

  const wizard = new ProfileWizard();

  // Every edit asks the app for the draft's problems (`JSON.stringify` reads the whole draft, so any field re-runs it).
  $effect(() => {
    const text = profiles.draft ? JSON.stringify(profiles.draft) : null;
    untrack(() => profiles.checkDraft(text));
  });

  const steps = [
    { n: 1, label: "Name" },
    { n: 2, label: "Surfaces" },
    { n: 3, label: "Tags" },
    { n: 4, label: "Validation" },
    { n: 5, label: "Detection" },
    { n: 6, label: "Broadcast" },
  ];

  const qId = $props.id();
  let keepBtn: HTMLButtonElement | undefined = $state();
  let cancelBtn: HTMLButtonElement | undefined = $state();
  let resumeTo: HTMLElement | null = null;
  // Cancel is re-rendered when the bar goes, so the old node cannot take focus back.
  let resumeCancel = false;

  // Past step 1 there is measured work: every close route asks first. Focus awaits `tick()` so a refused native close's
  // reopen in Modal (a microtask) runs before it and cannot take focus off Keep editing.
  async function request() {
    if (wizard.maxVisitedStep === 1) return wizard.close();
    if (!wizard.askingDiscard) {
      const a = document.activeElement;
      // On the native-close path the dialog is already shut and focus has left it: nothing to resume, the box takes it.
      resumeTo = a instanceof HTMLElement && keepBox()?.contains(a) ? a : null;
      resumeCancel = a === cancelBtn;
      // One destructive question on screen at a time.
      wizard.pendingRemove = null;
      wizard.pendingValidation = null;
      wizard.askingDiscard = true;
    }
    await tick();
    keepBtn?.focus();
  }

  async function keep() {
    const box = keepBox();
    const a = document.activeElement;
    // The operator may have moved on to another field while the bar was up: leave focus there. Any bar control
    // goes with the bar, so focus on one is not a move.
    const onBar = !a || a === document.body || a === box || (footer?.contains(a) ?? false);
    wizard.askingDiscard = false;
    await tick();
    if (!onBar) return;
    if (resumeCancel && cancelBtn) cancelBtn.focus();
    else if (resumeTo?.isConnected && box?.contains(resumeTo)) resumeTo.focus();
    else box?.focus();
  }

  let footer: HTMLElement | undefined = $state();
  const keepBox = () => footer?.closest("dialog") ?? null;

  $effect(() => {
    wizard.sync();
  });
</script>

{#if profiles.draft}
  <Modal close={() => (wizard.askingDiscard ? keep() : request())} ariaLabel="New study profile" dialogClass="w-[min(1000px,calc(100vw-2rem))] h-[min(720px,calc(100vh-2rem))] flex flex-col">
    <ModalHeader title="New study profile" close={request} />

    <nav class="px-6 py-4 border-b border-slate-100 bg-slate-50">
      <ol class="flex items-center justify-between gap-1">
        {#each steps as step, i (step.n)}
          {@const isCurrent = step.n === wizard.currentStep}
          {@const isVisited = step.n <= wizard.maxVisitedStep}
          {@const isDone = isVisited && wizard.stepValid[i] && !isCurrent}
          <li class="flex-1 flex items-center">
            <button
              type="button"
              onclick={() => wizard.goToStep(step.n)}
              disabled={!isVisited}
              aria-current={isCurrent ? "step" : undefined}
              class="flex items-center gap-2 group transition-opacity rounded-full p-0.5 sm:pr-2.5 disabled:cursor-not-allowed disabled:opacity-50 {isCurrent ? `${SELECTED} bg-white` : ''}"
              title={isVisited
                ? step.label
                : `${step.label} (not yet reached)`}
            >
              <span
                class="w-7 h-7 rounded-full flex items-center justify-center text-[11px] font-semibold transition-colors
                  {isCurrent
                  ? 'bg-white text-slate-800'
                  : isDone
                    ? 'bg-emerald-500 text-white'
                    : 'bg-white border border-slate-300 text-slate-500 group-enabled:group-hover:border-slate-400'}"
              >
                {#if isDone}
                  <svg
                    class="w-3.5 h-3.5"
                    fill="none"
                    stroke="currentColor"
                    stroke-width="3"
                    viewBox="0 0 24 24"
                  >
                    <path
                      stroke-linecap="round"
                      stroke-linejoin="round"
                      d="M5 13l4 4L19 7"
                    />
                  </svg>
                {:else}
                  {step.n}
                {/if}
              </span>
              <span
                class="text-[11px] font-medium hidden sm:inline
                {isCurrent
                  ? 'text-slate-800'
                  : isDone
                    ? 'text-slate-600'
                    : 'text-slate-400'}">{step.label}</span
              >
            </button>
            {#if i < steps.length - 1}
              <span
                class="flex-1 h-px mx-2 {isVisited && wizard.stepValid[i]
                  ? 'bg-emerald-300'
                  : 'bg-slate-200'}"
              ></span>
            {/if}
          </li>
        {/each}
      </ol>
    </nav>

    <div class="flex-1 min-h-0 flex flex-col md:flex-row">
      <div class="flex-1 min-w-0 overflow-y-auto px-6 py-6 space-y-4">
        {#if wizard.currentStep === 1}
          <NameStep {wizard} />
        {:else if wizard.currentStep === 2}
          <SurfacesStep {wizard} />
        {:else if wizard.currentStep === 3}
          <TagsStep {wizard} />
        {:else if wizard.currentStep === 4}
          <TargetsStep {wizard} />
        {:else if wizard.currentStep === 5}
          <DetectionStep {wizard} />
        {:else if wizard.currentStep === 6}
          <BroadcastStep {wizard} />
        {/if}

        <!-- Inline preview on narrow widths. -->
        {#if wizard.showPreview}
          <section class="md:hidden pt-2">
            <SectionLabel as="h3" class="mb-2">Preview</SectionLabel>
            <div
              class="bg-slate-100 border border-slate-200 rounded-lg h-[260px]"
            >
              <SurfacePreview surface={wizard.surface} />
            </div>
          </section>
        {/if}
      </div>

      <!-- Side preview, md+ only, on steps where it carries information. -->
      {#if wizard.showPreview}
        <aside
          class="hidden md:block md:w-[300px] shrink-0 bg-slate-100 border-l border-slate-200"
        >
          <div class="h-full flex flex-col">
            {#if wizard.surfaces.length > 1}
              <SectionLabel as="p" class="px-4 pt-3 truncate">
                Preview · {wizard.surface?.name || `Surface ${wizard.sel + 1}`}
              </SectionLabel>
            {/if}
            <div class="flex-1 min-h-0"><SurfacePreview surface={wizard.surface} /></div>
          </div>
        </aside>
      {/if}
    </div>

    {#if wizard.askingDiscard}
      <!-- The question sits beside its answers, not across the footer. -->
      <footer bind:this={footer} class="px-6 py-3 border-t border-slate-100 flex flex-wrap items-center justify-end gap-3 bg-white">
        <p id={qId} class="text-[12px] font-medium text-slate-800">Discard this draft?</p>
        <button bind:this={keepBtn} type="button" onclick={keep} aria-describedby={qId}
          class="px-3 py-1.5 text-[12px] font-medium rounded-md bg-white border border-slate-300 text-slate-700 hover:border-slate-400">Keep editing</button>
        <!-- Bad action tone: an irreversible loss, as the armed Remove surface. -->
        <button type="button" onclick={() => wizard.close()} data-tone="bad" data-tone-role="action"
          class="px-3 py-1.5 text-[12px] font-medium rounded-md {TONE.action.bad}">Discard draft</button>
      </footer>
    {:else}
    <footer
      bind:this={footer}
      class="px-6 py-3 border-t border-slate-100 flex items-center justify-between gap-2 bg-white"
    >
      <button
        bind:this={cancelBtn}
        onclick={request}
        class="px-3 py-1.5 text-[12px] font-medium text-slate-500 hover:text-slate-700 transition-colors"
        >Cancel</button
      >

      <div class="flex items-center gap-2">
        <!-- Next and Create stay shut while the check fails: say why on every step. -->
        {#if profiles.checkError}
          <span class="text-[11px] {TONE.text.bad} mr-1">Could not check this profile: {profiles.checkError}</span>
        {/if}
        {#if wizard.currentStep === 6}
          <!-- No step shows these: said where they hold Create. -->
          {#each wizard.problemsOf(["detection"]) as p}
            <span class="text-[11px] {TONE.text.bad} mr-1">{p.sentence}</span>
          {/each}
          <!-- Said before the click: no edit after it. -->
          <span class="text-[11px] text-slate-500 mr-1">
            Creating locks the profile. To change it later, duplicate it.
          </span>
        {/if}
        <button
          onclick={() => wizard.back()}
          disabled={wizard.currentStep === 1}
          class="px-3 py-1.5 text-[12px] font-medium text-slate-700 bg-slate-100 hover:bg-slate-200 rounded-md transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
          >Back</button
        >

        {#if wizard.currentStep < 6}
          <button
            onclick={() => wizard.next()}
            disabled={!wizard.currentStepOk}
            class="px-4 py-1.5 text-[12px] font-medium text-white bg-brand hover:bg-brand-dark rounded-md transition-colors shadow-sm shadow-brand/10 disabled:opacity-40 disabled:cursor-not-allowed"
            >Next</button
          >
        {:else}
          <!-- A refused create keeps the draft and every input (`commitDraft` toasts). -->
          <button
            onclick={() => profiles.commitDraft()}
            disabled={!profiles.isDraftValid}
            class="px-4 py-1.5 text-[12px] font-medium text-white bg-emerald-600 hover:bg-emerald-700 rounded-md transition-colors shadow-sm shadow-emerald-600/10 disabled:opacity-40 disabled:cursor-not-allowed"
            >Create profile</button
          >
        {/if}
      </div>
    </footer>
    {/if}
  </Modal>
{/if}
