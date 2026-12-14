<script lang="ts">
  import { profiles } from "$lib/profiles/profiles.svelte";
  import { shell } from "$lib/shell/shell.svelte";
  import { toasts } from "$lib/toasts/toasts.svelte";
  import "../app.css";
  import { onDestroy, onMount } from "svelte";
  import { fade } from "svelte/transition";
  import { cubicOut } from "svelte/easing";
  import { getName } from "@tauri-apps/api/app";
  import TopBar from "$lib/shell/TopBar.svelte";
  import ToastContainer from "$lib/toasts/ToastContainer.svelte";
  import ProfileManagerModal from "$lib/profiles/ProfileManagerModal.svelte";
  import ProfileInspectorModal from "$lib/profiles/ProfileInspectorModal.svelte";
  import ProfileEditorModal from "$lib/profiles/editor/ProfileEditorModal.svelte";

  let { children } = $props();

  let splashVisible = $state(true);

  let appName = $state("GazeDeck");

  onMount(() => {
    shell.start();

    getName()
      .then((n) => { if (n) appName = n; })
      .catch(() => {});

    const startTime = Date.now();
    // Long enough not to flash, short enough not to hold up a booted app (the 400 ms fade-out follows).
    const minSplashDurationMs = 300;

    const checkBoot = () => {
      if (shell.booted) {
        const elapsed = Date.now() - startTime;
        const remaining = Math.max(0, minSplashDurationMs - elapsed);
        setTimeout(() => {
          splashVisible = false;
        }, remaining);
      } else {
        setTimeout(checkBoot, 50);
      }
    };
    checkBoot();
  });

  onDestroy(() => { shell.stop(); });
</script>

<div class="h-screen w-screen bg-slate-100 text-slate-800 flex flex-col font-sans overflow-hidden relative">
  <!-- The one toast announcer, every screen. Outside both splash blocks: a region created together with its text is not
       read, and boot toasts arrive during the splash. The line, its list and the float stack carry no live role. -->
  <div class="sr-only" role="status" aria-live="polite" data-toast-announcer>
    {#each toasts.toasts as toast (toast.id)}
      <p>{toast.message}</p>
    {/each}
    <!-- div, not p: a toast is a `p` child. -->
    <div data-status-line>{toasts.status}</div>
  </div>
  <!-- Present from boot for the same reason; only data loss is urgent enough to interrupt. -->
  <div class="sr-only" role="alert" data-alert-line>{toasts.alert}</div>

  {#if splashVisible}
    <div
      out:fade={{ duration: 400, easing: cubicOut }}


      class="fixed inset-0 z-[100] flex flex-col items-center justify-center bg-slate-50 text-slate-800 select-none overflow-hidden"
      data-tauri-drag-region
    >
      <div class="relative z-10 flex flex-col items-center text-center p-8 max-w-sm">
        <div class="mb-6 flex items-center justify-center">
          <img src="/tauri.svg" alt="Tauri Logo" class="w-24 h-24 select-none pointer-events-none" />
        </div>

        <div class="flex items-center gap-2.5 text-xs text-slate-500 font-medium">
          <svg data-wait class="w-4 h-4 text-slate-600 animate-spin" fill="none" viewBox="0 0 24 24">
            <circle class="opacity-20" cx="12" cy="12" r="9" stroke="currentColor" stroke-width="2.5"></circle>
            <path class="opacity-80" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" d="M12 3a9 9 0 019 9"></path>
          </svg>
          <span>Initialising study profiles…</span>
        </div>
      </div>

      <div class="absolute bottom-6 text-[11px] font-mono text-slate-400 tracking-wider">
        {appName} {shell.appVersion}
      </div>
    </div>
  {/if}

  {#if !splashVisible}
    <!-- The shell fades in as the splash fades out. -->
    <div
      in:fade={{ duration: 400, easing: cubicOut }}
      class="h-full w-full flex flex-col overflow-hidden"
    >
      <TopBar />

      <main class="flex-1 relative flex overflow-hidden">
        <div class="flex-1 overflow-y-auto relative">
          {@render children()}
        </div>
      </main>

      <ToastContainer />

      {#if profiles.managerOpen}
        <ProfileManagerModal />
      {/if}
      <ProfileInspectorModal />
      <ProfileEditorModal />
    </div>
  {/if}
</div>

<style>
  :global(body) { margin: 0; padding: 0; }
  :global(*) { box-sizing: border-box; }
</style>
