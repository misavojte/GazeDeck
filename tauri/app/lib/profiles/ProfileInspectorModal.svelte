<script lang="ts">
  import { devices } from "$lib/devices/devices.svelte";
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { sessions } from "$lib/sessions/sessions.svelte";
  import SurfacePreview from "$lib/profiles/SurfacePreview.svelte";
  import SurfaceCard from "$lib/profiles/SurfaceCard.svelte";
  import Modal from "$lib/ui/Modal.svelte";
  import ModalHeader from "$lib/ui/ModalHeader.svelte";
  import SectionLabel from "$lib/ui/SectionLabel.svelte";
  import { TONE } from "$lib/tone";

  // Read-only inspector of a locked profile, opened from the manager. Its only mutation is Delete, behind a confirm. Closing returns to the manager.

  let profile = $derived(
    profiles.inspectedProfileId
      ? profiles.profiles.find((p) => p.id === profiles.inspectedProfileId) ?? null
      : null,
  );

  // One card per surface, at most one expanded; the preview shows the last opened.
  let sel = $state(0);
  let open = $state(true);
  function toggle(i: number) {
    open = !(open && sel === i);
    sel = i;
  }
  let surface = $derived(profile?.surfaces[sel] ?? profile?.surfaces[0] ?? null);
  let tagEntries = $derived(
    surface ? (Object.entries(surface.tag_layouts) as [string, number[][]][]) : [],
  );

  function px(p: any): number { return (p?.x ?? p?.[0]) ?? 0; }
  function py(p: any): number { return (p?.y ?? p?.[1]) ?? 0; }
  /** To 0.1 mm, no trailing zeros: 12.5 must not read 13. */
  function mm(v: number): string { return String(Math.round(v * 10) / 10); }

  function close() {
    profiles.closeInspector({ reopenManager: true });
  }

  function dismiss() {
    profiles.closeInspector({ reopenManager: false });
  }

  // Inline two-step confirm: `window.confirm()` is stubbed in Tauri 2's WebView and returns at once (a silent no-op).
  let confirming = $state(false);
  /** Its recordings stay on disk but no screen lists a recording of a deleted profile; the confirm says how many leave the Sessions list. */
  let nRecordings = $derived(profile ? sessions.recordingsOf(profile).length : 0);
  let confirmTimer: ReturnType<typeof setTimeout> | null = null;

  function armConfirm() {
    confirming = true;
    if (confirmTimer) clearTimeout(confirmTimer);
    confirmTimer = setTimeout(() => (confirming = false), 4000);
  }

  /** Activates the inspected profile without going back to its row. */
  async function useProfile() {
    if (!profile) return;
    const id = profile.id;
    dismiss();
    await profiles.switchProfile(id);
  }

  async function onDelete() {
    if (!profile) return;
    if (!confirming) {
      armConfirm();
      return;
    }
    if (confirmTimer) clearTimeout(confirmTimer);
    confirming = false;
    const id = profile.id;
    await profiles.deleteProfileById(id);
    profiles.closeInspector({ reopenManager: true });
  }

</script>

{#if profile}
  <Modal close={dismiss} ariaLabel="Profile details" dialogClass="w-[min(960px,calc(100vw-2rem))] h-[min(680px,calc(100vh-2rem))] flex flex-col">
    <ModalHeader title={profile.name} back={close} backLabel="Back to profiles" close={dismiss} />

    <div class="flex-1 min-h-0 flex flex-col md:flex-row">

      <div class="flex-1 min-w-0 overflow-y-auto px-6 py-5 space-y-6">

        <section class="space-y-2">
          <SectionLabel as="h3">Surface{profile.surfaces.length === 1 ? "" : "s"}</SectionLabel>
          {#each profile.surfaces as s, i (i)}
            <SurfaceCard index={i} surface={s} expanded={open && i === sel} ontoggle={() => toggle(i)}>
              <dl class="grid grid-cols-2 gap-x-6 gap-y-1 text-[12px]">
                <div class="flex justify-between border-b border-slate-100 py-1">
                  <dt class="text-slate-500">Width</dt>
                  <dd class="text-slate-800 font-mono">{s.width_mm} mm</dd>
                </div>
                <div class="flex justify-between border-b border-slate-100 py-1">
                  <dt class="text-slate-500">Height</dt>
                  <dd class="text-slate-800 font-mono">{s.height_mm} mm</dd>
                </div>
                <div class="flex justify-between border-b border-slate-100 py-1">
                  <dt class="text-slate-500">Validation</dt>
                  <dd class="text-slate-800 font-mono">
                    {(s.validation_targets?.length ?? 0) > 0
                      ? `${s.validation_targets.length} target${s.validation_targets.length === 1 ? "" : "s"}`
                      : "none"}
                  </dd>
                </div>
              </dl>
              {#if tagEntries.length > 0}
                <div class="rounded-lg border border-slate-200 bg-white divide-y divide-slate-100 overflow-hidden">
                  {#each tagEntries as [id, corners]}
                    {@const tlx = px(corners[0])}
                    {@const tly = py(corners[0])}
                    {@const brx = px(corners[2])}
                    {@const sizeMm = Math.abs(brx - tlx)}
                    <div class="text-[11px] px-3 py-1.5 font-mono text-slate-700 tabular-nums">
                      #{id}
                      <span class="text-slate-500 ml-1">
                        ({mm(tlx)}, {mm(tly)}) · {mm(sizeMm)} mm
                      </span>
                    </div>
                  {/each}
                </div>
              {:else}
                <p class="text-[11px] text-slate-400 italic">No tags defined.</p>
              {/if}
            </SurfaceCard>
          {/each}
        </section>

        <section class="space-y-2">
          <SectionLabel as="h3">Broadcast</SectionLabel>
          <p class="text-[12px] text-slate-700 font-mono">
            ws://{profile.bcast_host}:{profile.bcast_port}
          </p>
          {#if profile.record_evidence === false}
            <p class="text-[12px] {TONE.text.warn}" data-tone="warn" data-tone-role="text">Sessions are not recorded: gaze is only broadcast.</p>
          {/if}
          {#if profile.validation_enabled === false}
            <p class="text-[12px] {TONE.text.warn}" data-tone="warn" data-tone-role="text">Validation is off in this study.</p>
          {/if}
        </section>

        <section class="space-y-2">
          <SectionLabel as="h3">AprilTag detection</SectionLabel>
          <dl class="grid grid-cols-3 gap-x-4 text-[12px]">
            <div class="flex justify-between border-b border-slate-100 py-1">
              <dt class="text-slate-500">Decimate</dt>
              <dd class="text-slate-800 font-mono">{profile.detection_config.quad_decimate}</dd>
            </div>
            <div class="flex justify-between border-b border-slate-100 py-1">
              <dt class="text-slate-500">Sharpen</dt>
              <dd class="text-slate-800 font-mono">{profile.detection_config.decode_sharpening}</dd>
            </div>
            <div class="flex justify-between border-b border-slate-100 py-1">
              <dt class="text-slate-500">Threads</dt>
              <dd class="text-slate-800 font-mono">{profile.detection_config.nthreads}</dd>
            </div>
            <div class="flex justify-between border-b border-slate-100 py-1">
              <dt class="text-slate-500">Max pose age</dt>
              <dd class="text-slate-800 font-mono">{profile.detection_config.max_pose_age_ms ?? 50} ms</dd>
            </div>
            <div
              class="flex justify-between border-b border-slate-100 py-1"
              title="How far the head may turn while the last surface position is carried forward by the measured head movement"
            >
              <dt class="text-slate-500">Motion budget</dt>
              <dd class="text-slate-800 font-mono">{profile.detection_config.motion_budget_deg}°</dd>
            </div>
          </dl>
        </section>

        <!-- Inline preview, narrow widths only. -->
        <section class="md:hidden">
          <SectionLabel as="h3" class="mb-2">Preview</SectionLabel>
          <div class="bg-slate-100 border border-slate-200 rounded-lg h-[260px]">
            <SurfacePreview {surface} />
          </div>
        </section>
      </div>

      <aside class="hidden md:block md:w-[300px] shrink-0 bg-slate-100 border-l border-slate-200">
        <SurfacePreview {surface} />
      </aside>
    </div>

    <footer class="px-6 py-3 border-t border-slate-100 flex items-center justify-between bg-white">
      <span class="text-[11px] text-slate-500 font-mono">
        {#if confirming}
          {nRecordings > 0
            ? nRecordings === 1
              ? "Its recording stays on disk but leaves the Sessions list."
              : `Its ${nRecordings} recordings stay on disk but leave the Sessions list.`
            : "Past sessions are preserved."}
          Click again to confirm.
        {/if}
      </span>
      <div class="flex items-center gap-2">
      <button
        onclick={onDelete}
        class="px-3 py-1.5 text-[12px] font-medium rounded-md transition-colors {confirming
          ? 'text-white bg-rose-600 hover:bg-rose-700 shadow-sm'
          : 'text-rose-700 bg-rose-50 hover:bg-rose-100 border border-rose-200'}"
      >
        {confirming ? "Confirm delete" : "Delete profile"}
      </button>
      {#if profiles.activeProfile?.id !== profile.id}
        <button
          onclick={useProfile}
          disabled={devices.isSessionLocked || profiles.switching}
          class="px-3 py-1.5 text-[12px] font-medium text-white bg-brand hover:bg-brand-dark rounded-md transition-colors shadow-sm shadow-brand/10 disabled:opacity-40 disabled:cursor-not-allowed"
        >
          Use this profile
        </button>
      {/if}
      </div>
    </footer>
  </Modal>
{/if}
