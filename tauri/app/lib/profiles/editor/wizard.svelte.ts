// Six-step profile wizard state. One instance from the always-mounted ProfileEditorModal: inputs survive
// leaving a step; only `close()` and `sync()` (draft-null branch) reset. Steps take it as a prop.
// `profiles.commitDraft()` writes; until then everything lives in `profiles.draft`.

import { profiles } from "$lib/profiles/profiles.svelte";
import { toasts } from "$lib/toasts/toasts.svelte";
import * as api from "$lib/api";
import { newSurface, nextFreeTagId, surfaceInSentence, validationSurfaceIndex } from "$lib/profiles/surfaces";
import type { ProfileField, ProfileProblem } from "$lib/types";
import { genPositions, tagCorners, tagsOverlap, type GenTagCount } from "./tag-layout";

/** The fields each step edits: its Next waits on the app's check having none of them. Detection only holds Create. */
const STEP_FIELDS: ProfileField[][] = [["name"], ["surfaces", "size"], ["tags"], ["targets"], [], ["broadcast"]];

/** Sorts top-to-bottom, left-to-right and re-stamps T1..Tn: labels follow placement order, never operator input. */
function relabel(list: { x_norm: number; y_norm: number }[]) {
  return list
    .slice()
    .sort((a, b) => a.y_norm - b.y_norm || a.x_norm - b.x_norm)
    .map((t, i) => ({ x_norm: t.x_norm, y_norm: t.y_norm, label: `T${i + 1}` }));
}

export class ProfileWizard {
  currentStep = $state(1);
  // Highest step visited: forward jumps beyond it are blocked and a step's check needs a visit, so a pre-filled
  // default (step 4) shows no check before the operator has seen it.
  maxVisitedStep = $state(1);
  /** "Auto from size" already applied on entering Step 4 of a new profile. */
  autoAppliedForStep4 = $state(false);
  /** The open draft was seen by `sync()` (validation choice seeded once per draft). */
  draftSeen = $state(false);

  // Tag layout transient form state.
  newTagId = $state(0);
  newTagX = $state(0);
  newTagY = $state(0);
  newTagSize = $state(50);

  genTagCount = $state<GenTagCount>("4");
  genMarginX = $state(10);
  genMarginY = $state(10);
  genTagSize = $state(50);
  genStartId = $state(0);
  pilotingCards = $state("1.00");

  // Two separate entry paths (symmetric generator vs manual placement); one is chosen upfront.
  tagMode = $state<"auto" | "manual">("auto");

  // The surface the forms and preview point at (`surfaces[sel]`; steps 2-4 edit only it). Its card is expanded while
  // `open`; every card can be closed and the preview keeps the last one opened.
  sel = $state(0);
  open = $state(true);
  surfaces = $derived(profiles.draft?.surfaces ?? []);
  surface = $derived(this.surfaces[this.sel] ?? null);
  // Surface validation runs on: editor state, not derived from which has targets (deleting the last target must not
  // make the choice vanish). Seeded from the draft when it opens.
  valSel = $state(0);
  vIdx = $derived(Math.min(this.valSel, Math.max(this.surfaces.length - 1, 0)));
  /** Inline confirmations for deleting entered data; `window.confirm` is stubbed in Tauri's WebView, so a second click confirms. */
  pendingValidation = $state<number | null>(null);
  pendingRemove = $state<number | null>(null);
  /** The footer shows "Discard this draft?" in place of Back and Next. */
  askingDiscard = $state(false);
  movedValidationNote = $state<string | null>(null);
  widthMm = $derived(this.surface?.width_mm ?? 0);
  heightMm = $derived(this.surface?.height_mm ?? 0);
  tagEntries = $derived(this.surface ? Object.entries(this.surface.tag_layouts) : []);
  tagCount = $derived(this.tagEntries.length);

  // Transient "add" row state; the placed list is `surface.validation_targets`, labels auto-assigned by `relabel()`.
  newTargetXmm = $state(0);
  newTargetYmm = $state(0);
  targets = $derived(this.surface?.validation_targets ?? []);
  targetCount = $derived(this.targets.length);
  /** Out-of-range input is rejected, never clamped: a units typo must be visible. */
  targetAddError = $state<string | null>(null);

  /** The app's latest check of the draft; sentences, advisories and limits come from it. */
  check = $derived(profiles.draftCheck);
  limits = $derived(profiles.limits);
  /** Advisories of the open surface; absent while unchecked or unreadable. */
  advice = $derived(this.check?.surfaces[this.sel]);
  closestPairMm = $derived(this.advice?.closest_pair_mm ?? null);
  /** A hint, not a gate: the pose measures the real distance. */
  layoutReachMm = $derived(this.advice?.reach_mm ?? null);
  /** "T3 on tag 1": unmarkable without destroying that tag's decode. Reported, never refused. */
  targetsOnTags = $derived((this.advice?.targets_on_tags ?? []).map((t) => `${t.label} on tag ${t.tag_id}`));
  /** "0 (by 1.6 mm)": the border exists only if the surround is light, which the profile cannot say. */
  tagsShortOfQuiet = $derived((this.advice?.quiet_short ?? []).map((q) => `${q.tag_id} (by ${q.short_mm.toFixed(1)} mm)`));

  // Per-step validity from the latest check: the stepper check. Next also needs it to answer the current draft.
  stepValid = $derived(
    STEP_FIELDS.map((fields) => this.check !== null && this.problemsOf(fields).length === 0),
  );
  currentStepOk = $derived(
    this.currentStep === 5 || (profiles.checkCurrent && this.stepValid[this.currentStep - 1]),
  );
  step3Ok = $derived(this.stepValid[2]);
  // Name already used: warns, never blocks (the picker and top bar show names, so twins confuse).
  nameTaken = $derived.by(() => {
    const n = profiles.draft?.name.trim().toLowerCase() ?? "";
    return n.length > 0 && profiles.profiles.some((p) => p.name.trim().toLowerCase() === n);
  });
  showPreview = $derived(this.currentStep === 2 || this.currentStep === 3 || this.currentStep === 4);

  genProblem = $derived.by(() => {
    if (this.genTagSize <= 0 || this.widthMm <= 0 || this.heightMm <= 0) return null;
    const positions = this.genPositions();
    if (positions.length === 0) return "Tags don't fit. Reduce size or margin.";
    if (tagsOverlap(positions, this.genTagSize)) {
      return "Tags would overlap. Reduce size or margin.";
    }
    return null;
  });

  /** Advisory: `tagsShortOfQuiet` before Generate is pressed. */
  genMarginWarning = $derived.by(() => {
    if (this.genTagSize <= 0) return null;
    const quiet = this.genTagSize / 8;
    const tight = Math.min(this.genMarginX, this.genMarginY);
    if (tight >= quiet) return null;
    return `Margin ${tight} mm is under the ${quiet.toFixed(2)} mm white border `
      + `a ${this.genTagSize} mm tag needs: edge tags will not decode unless the surround is light.`;
  });

  /** The latest check's problems of `fields`; with `i`, those on surface `i`, where the validation surface also takes the
   *  set-level target ones. */
  problemsOf(fields: ProfileField[], i?: number): ProfileProblem[] {
    return (this.check?.problems ?? []).filter(
      (p) =>
        fields.includes(p.field)
        && (i === undefined || p.surface === i || (p.surface === null && p.field === "targets" && i === this.vIdx)),
    );
  }

  /** Surface `i` has no problem of `fields` in a check that is back. */
  okAt(fields: ProfileField[], i: number): boolean {
    return this.check !== null && this.problemsOf(fields, i).length === 0;
  }

  tagsOk(i: number): boolean {
    return this.okAt(["tags"], i);
  }

  // ── Tags ──────────────────────────────────────────────────────────────

  private genPositions(): [number, number][] {
    return genPositions(this.genTagCount, this.genMarginX, this.genMarginY, this.genTagSize, this.widthMm, this.heightMm);
  }

  addTag() {
    if (!profiles.draft) return;
    // Square in mm: the only shape the pose math accepts.
    profiles.draft.surfaces[this.sel].tag_layouts[this.newTagId] =
      tagCorners(this.newTagX, this.newTagY, this.newTagSize);
    this.newTagId++;
  }

  removeTag(id: number) {
    if (!profiles.draft) return;
    delete profiles.draft.surfaces[this.sel].tag_layouts[id];
  }

  generateTags() {
    if (!profiles.draft) return;
    const positions = this.genPositions();
    if (positions.length === 0 || tagsOverlap(positions, this.genTagSize)) return;
    const layouts: Record<number, [number, number][]> = {};
    positions.forEach(([x, y], i) => {
      layouts[this.genStartId + i] = tagCorners(x, y, this.genTagSize);
    });
    profiles.draft.surfaces[this.sel].tag_layouts = layouts;
    this.newTagId = this.genStartId + positions.length;
  }

  // ── Navigation ────────────────────────────────────────────────────────

  goToStep(n: number) {
    if (n < 1 || n > 6) return;
    // Forward jumps go through Next so each step is seen.
    if (n > this.maxVisitedStep) return;
    this.enterStep(n);
  }
  next() {
    if (this.currentStep < 6 && this.currentStepOk) this.enterStep(this.currentStep + 1);
  }
  /** Enter right after typing: the check of what was typed is still out, so wait for it, then Next as the button would. */
  async nextWhenChecked() {
    await profiles.checkSettled();
    this.next();
  }
  back() {
    if (this.currentStep > 1) this.enterStep(this.currentStep - 1);
  }
  /** Validation opens on the validation surface, Tags on the first surface without a usable layout. */
  private enterStep(n: number) {
    this.currentStep = n;
    if (n === 4) this.selectSurface(this.vIdx);
    else if (n === 3) {
      const todo = this.surfaces.findIndex((_, i) => !this.tagsOk(i));
      this.selectSurface(todo >= 0 ? todo : this.sel);
    }
  }

  // ── Validation targets ────────────────────────────────────────────────

  // Every preset uses the backend generator: the one definition, and it keeps points off the tags.
  applyPreset(kind: "1" | "5" | "9" | "auto") {
    if (!profiles.draft) return;
    this.targetAddError = null;
    const density = kind === "auto" ? undefined : (Number(kind) as 1 | 5 | 9);
    const sel = this.sel;
    api
      .computeDefaultValidationTargets(
        this.widthMm,
        this.heightMm,
        profiles.draft.surfaces[sel].tag_layouts,
        density ?? null,
      )
      .then((ts) => {
        if (profiles.draft) profiles.draft.surfaces[this.sel].validation_targets = relabel(ts);
      })
      .catch(() => toasts.pushToast("error", "Failed to compute targets"));
  }

  addTarget() {
    if (!profiles.draft) return;
    const { widthMm, heightMm, newTargetXmm, newTargetYmm } = this;
    if (widthMm <= 0 || heightMm <= 0) return;
    if (this.limits && this.targets.length >= this.limits.max_targets) return;
    // Reject, never clamp: snapping 3000 mm onto a 297 mm surface hides a units typo until session time.
    if (!Number.isFinite(newTargetXmm) || newTargetXmm < 0 || newTargetXmm > widthMm) {
      this.targetAddError = `X must be between 0 and ${widthMm} mm (surface width).`;
      return;
    }
    if (!Number.isFinite(newTargetYmm) || newTargetYmm < 0 || newTargetYmm > heightMm) {
      this.targetAddError = `Y must be between 0 and ${heightMm} mm (surface height).`;
      return;
    }
    this.targetAddError = null;
    profiles.draft.surfaces[this.sel].validation_targets = relabel([
      ...this.targets,
      { x_norm: newTargetXmm / widthMm, y_norm: newTargetYmm / heightMm },
    ]);
  }

  removeTarget(label: string) {
    if (!profiles.draft) return;
    this.targetAddError = null;
    profiles.draft.surfaces[this.sel].validation_targets = relabel(
      this.targets.filter((t) => t.label !== label),
    );
  }

  // ── Surfaces ──────────────────────────────────────────────────────────

  isOpen(i: number): boolean {
    return this.open && i === this.sel;
  }

  toggleSurface(i: number) {
    if (this.isOpen(i)) {
      this.open = false;
      this.pendingRemove = null;
      return;
    }
    this.selectSurface(i);
  }

  /** Expands its card. The generator's Start ID moves past every other surface's ids, so a new layout never clashes with printed tags. */
  selectSurface(i: number) {
    this.sel = i;
    this.open = true;
    this.targetAddError = null;
    this.pendingRemove = null;
    const own = Object.keys(this.surfaces[i]?.tag_layouts ?? {}).map(Number);
    const free = nextFreeTagId(this.surfaces, i);
    // Regenerating keeps the surface's own numbering (printed tags stay valid); a clash with a neighbour is flagged.
    this.genStartId = own.length > 0 ? Math.min(...own) : free;
    this.newTagId = Math.max(free, ...own.map((id) => id + 1));
  }

  addSurface() {
    if (!profiles.draft || (this.limits && this.surfaces.length >= this.limits.max_surfaces)) return;
    profiles.draft.surfaces.push(newSurface(this.surfaces));
    this.selectSurface(profiles.draft.surfaces.length - 1);
  }

  /** First click arms, second removes. */
  removeSurface(i: number) {
    if (!profiles.draft || this.surfaces.length <= 1) return;
    if (this.pendingRemove !== i) {
      this.pendingRemove = i;
      return;
    }
    this.pendingRemove = null;
    const wasValidation = i === this.vIdx;
    profiles.draft.surfaces.splice(i, 1);
    if (this.valSel > i) this.valSel -= 1;
    this.selectSurface(Math.min(this.sel, profiles.draft.surfaces.length - 1));
    // Removing the validation surface hands validation to the first, with a fresh pattern, so the profile stays creatable.
    if (wasValidation) {
      this.valSel = 0;
      this.movedValidationNote = `Validation moved to ${surfaceInSentence(this.surfaces[0]?.name, "the first surface")}.`;
      this.selectSurface(0);
      this.applyPreset("auto");
    }
  }

  /** Swaps with neighbour `i + d`: position is the index consumers receive. Selection and validation choice follow their surfaces. */
  moveSurface(i: number, d: -1 | 1) {
    const j = i + d;
    if (!profiles.draft || j < 0 || j >= this.surfaces.length) return;
    const [moved] = profiles.draft.surfaces.splice(i, 1);
    profiles.draft.surfaces.splice(j, 0, moved);
    if (this.valSel === i) this.valSel = j;
    else if (this.valSel === j) this.valSel = i;
    if (this.sel === i) this.sel = j;
    else if (this.sel === j) this.sel = i;
    this.pendingRemove = null;
    this.pendingValidation = null;
  }

  /** Clears the old surface's targets and lays the auto pattern on the new one; asks first when targets would be lost. */
  setValidationSurface(i: number) {
    if (!profiles.draft || i === this.vIdx) return;
    const losing = this.surfaces[this.vIdx]?.validation_targets?.length ?? 0;
    if (losing > 0 && this.pendingValidation !== i) {
      // The question is asked inside that card.
      this.selectSurface(i);
      this.pendingValidation = i;
      return;
    }
    this.pendingValidation = null;
    this.movedValidationNote = null;
    profiles.draft.surfaces.forEach((x, j) => {
      if (j !== i) x.validation_targets = [];
    });
    this.valSel = i;
    this.selectSurface(i);
    this.applyPreset("auto");
  }

  // ── Open and close ────────────────────────────────────────────────────

  /** Discard draft, and every close on step 1: discards the draft; step, selection, prompts and tag mode reset, generator and manual inputs are kept. */
  close() {
    profiles.discardDraft();
    this.askingDiscard = false;
    this.sel = 0;
    this.open = true;
    this.valSel = 0;
    this.pendingValidation = null;
    this.pendingRemove = null;
    this.movedValidationNote = null;
    this.currentStep = 1;
    this.maxVisitedStep = 1;
    this.tagMode = "auto";
    this.autoAppliedForStep4 = false;
  }

  /** Body of the modal's `$effect`: reset on a fresh draft, advance `maxVisitedStep`, apply "Auto from size" on first entry to Step 4 of a new profile. */
  sync() {
    if (!profiles.draft) {
      this.askingDiscard = false;
      this.currentStep = 1;
      this.maxVisitedStep = 1;
      this.autoAppliedForStep4 = false;
      this.sel = 0;
      this.open = true;
      this.draftSeen = false;
      return;
    }
    if (!this.draftSeen) {
      this.draftSeen = true;
      this.valSel = Math.max(validationSurfaceIndex(profiles.draft.surfaces), 0);
    }
    if (this.currentStep > this.maxVisitedStep) this.maxVisitedStep = this.currentStep;

    // Once per draft: returning must not overwrite hand-placed targets.
    if (this.currentStep === 4 && profiles.isNewDraft && !this.autoAppliedForStep4) {
      this.autoAppliedForStep4 = true;
      this.selectSurface(this.vIdx);
      this.applyPreset("auto");
    }
  }
}
