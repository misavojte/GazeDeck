// Profiles on disk, the active one, the editor draft, manager, inspector.
// Imports only toasts (`core/tests/layering.rs`); the recorder reacts to an active change via `setActiveChangeReaction`.

import * as api from "../api";
import { toasts } from "../toasts/toasts.svelte";
import type { ProfileCheck, ProfileChoice, ProfileLimits, StudyProfile } from "../types";

class Profiles {
  // Invariant: every profile in `profiles` and `activeProfile` is locked (backend forces `is_locked`).
  // A new profile is an in-memory `draft` committed via `commitDraft()` -> `api.createProfile`, the only write path.
  profiles = $state<StudyProfile[]>([]);
  activeProfile = $state<StudyProfile | null>(null);
  /** Why a remembered profile did not open at launch; shown until a profile is chosen. */
  profileProblem = $state<string | null>(null);
  /** Profile being composed; non-null = editor open. */
  draft = $state<StudyProfile | null>(null);
  /** `draft` is new, not duplicated from a template. */
  isNewDraft = $state(false);
  /** The app's latest check of `draft` (sentences, advisories); `null` until one is back for this draft or after a refused check. */
  draftCheck = $state<ProfileCheck | null>(null);
  /** `draftCheck` answers the draft as it is now: only then may Next and Create pass. */
  checkCurrent = $state(false);
  /** Why the last check call failed; `null` once one succeeds. */
  checkError = $state<string | null>(null);
  /** From the last check; kept across drafts (the app's constants). `null` before the first. */
  limits = $state<ProfileLimits | null>(null);
  private checkSeq = 0;
  private checking: Promise<unknown> = Promise.resolve();

  /** Profile-manager modal open. */
  managerOpen = $state(false);

  /** Id of the open read-only inspector; closing returns to the manager. */
  inspectedProfileId = $state<string | null>(null);

  /** Recorder's reaction to an active-id change; returns the label suffix for the profile toast, or null.
   *  One slot: re-registering replaces (HMR never stacks). */
  private activeChangeReaction: (() => string | null) | null = null;

  setActiveChangeReaction(fn: () => string | null) {
    this.activeChangeReaction = fn;
  }

  get isProfileLocked(): boolean {
    return this.activeProfile?.is_locked ?? false;
  }

  /** Final Create gate: the app's check of the draft as it is now lists no problem. */
  get isDraftValid(): boolean {
    return this.draft !== null && this.checkCurrent && this.draftCheck?.problems.length === 0;
  }

  /** Asks the app to check `text` (the draft's JSON, `null` = no draft). Latest wins: a reply for an older edit is dropped; until
   *  this one is back the gates stay shut, while the older sentences stay on screen. */
  checkDraft(text: string | null) {
    const seq = ++this.checkSeq;
    this.checkCurrent = false;
    if (text === null) {
      this.draftCheck = null;
      this.checkError = null;
      return;
    }
    this.checking = api
      .checkProfile(text)
      .then((c) => {
        if (seq !== this.checkSeq) return;
        this.draftCheck = c;
        this.limits = c.limits;
        this.checkError = null;
        this.checkCurrent = true;
      })
      .catch((e) => {
        if (seq !== this.checkSeq) return;
        // Never the earlier reply: it answered another draft.
        this.draftCheck = null;
        this.checkError = String(e);
      });
  }

  /** Resolves once the check of the draft as it is now is back or failed (an edit meanwhile is waited for too). */
  async checkSettled() {
    let p: Promise<unknown>;
    do {
      p = this.checking;
      await p;
    } while (p !== this.checking);
  }

  /** A new draft starts with no answer: an earlier draft's must not open its gates. */
  private setDraft(d: StudyProfile | null) {
    this.draft = d;
    this.draftCheck = null;
    this.checkCurrent = false;
    this.checkSeq++;
  }

  async loadProfiles() {
    try {
      this.profiles = await api.getProfiles();
    } catch (e) {
      console.error(e);
    }
  }

  async loadActiveProfile() {
    try {
      const profile = await api.getActiveProfile();
      this.applyActiveProfile(profile);
      if (!profile) this.profileProblem = await api.getProfileProblem();
    } catch (e) {
      console.error(e);
    }
  }

  /** A saved exclusion set (`set_profile_excluded`'s answer) onto the local copies. */
  noteExcluded(id: string, excluded: string[]) {
    if (this.activeProfile?.id === id) this.activeProfile.excluded = excluded;
    const listed = this.profiles.find((p) => p.id === id);
    if (listed) listed.excluded = excluded;
  }

  /** Every active-profile change goes through here. Nothing of the previous study carries over.
   *  Returns the reaction's label suffix for `announceProfile`, null when the id did not change. */
  applyActiveProfile(profile: StudyProfile | null): string | null {
    const changed = (profile?.id ?? null) !== (this.activeProfile?.id ?? null);
    this.activeProfile = profile;
    if (profile) this.profileProblem = null;
    if (!changed) return null;
    return this.activeChangeReaction?.() ?? null;
  }

  /** After the operator chose a profile: says once any remember failure and the label outcome (`labelSuffix`). */
  announceProfile(verb: string, choice: ProfileChoice, labelSuffix: string | null) {
    toasts.pushToast("info", `${verb} "${choice.profile.name}"${labelSuffix ?? ""}`);
    if (choice.warning) toasts.pushToast("warn", choice.warning);
  }

  // ── Profile mutations ──────────────────────────────────────────────────

  /** One switch at a time: the app applies switches in lock order, replies may arrive in any. */
  switching = $state(false);

  async switchProfile(id: string) {
    if (this.switching) return;
    this.switching = true;
    try {
      const choice = await api.setActiveProfile(id);
      const suffix = this.applyActiveProfile(choice.profile);
      this.announceProfile("Switched to profile", choice, suffix);
    } catch (e: any) {
      toasts.pushToast("error", `Switch failed: ${e}`);
    } finally {
      this.switching = false;
    }
  }

  async deleteProfileById(id: string) {
    try {
      await api.deleteProfile(id);
      toasts.pushToast("info", "Profile deleted");
      await this.loadProfiles();
      // Deleting the active profile leaves it null (as the backend does): the no-profile state shows.
      if (this.activeProfile && this.activeProfile.id === id) {
        this.applyActiveProfile(null);
      }
    } catch (e: any) {
      toasts.pushToast("error", `Delete failed: ${e}`);
    }
  }

  // ── Inspector navigation ───────────────────────────────────────────────

  openInspector(id: string) {
    this.inspectedProfileId = id;
    this.managerOpen = false;
  }

  closeInspector(opts: { reopenManager?: boolean } = {}) {
    this.inspectedProfileId = null;
    if (opts.reopenManager ?? true) this.managerOpen = true;
  }

  // ── Draft (in-memory profile being composed) ───────────────────────────
  // `startDraft()` seeds a blank or templated copy, the editor mutates `draft`, `commitDraft()` writes.

  /** `template`: deep clone with a new id and `is_locked` cleared (cosmetic; the backend re-stamps both). */
  startDraft(template?: StudyProfile) {
    if (template) {
      const clone: StudyProfile = JSON.parse(
        JSON.stringify($state.snapshot(template)),
      );
      clone.id = "";
      clone.is_locked = false;
      clone.name = `${template.name} (Copy)`;
      this.setDraft(clone);
      this.isNewDraft = false;
    } else {
      this.setDraft({
        id: "",
        name: "",
        // Left out of the JSON: the app fills the reference thresholds (no second copy of them here).
        fixations: undefined as unknown as StudyProfile["fixations"],
        excluded: [],
        detection_config: {
          quad_decimate: 2.0,
          decode_sharpening: 0.25,
          nthreads: 4,
          max_pose_age_ms: 50,
          motion_budget_deg: 20,
        },
        surfaces: [{
          name: "Surface 1",
          width_mm: 297,
          height_mm: 210,
          tag_layouts: {},
          // Pre-seeded 5-cross; labels T1..Tn top-to-bottom, left-to-right (as the Validation step re-applies).
          validation_targets: [
            { x_norm: 0.25, y_norm: 0.25, label: "T1" },
            { x_norm: 0.75, y_norm: 0.25, label: "T2" },
            { x_norm: 0.5, y_norm: 0.5, label: "T3" },
            { x_norm: 0.25, y_norm: 0.75, label: "T4" },
            { x_norm: 0.75, y_norm: 0.75, label: "T5" },
          ],
          validation_accuracy_threshold_deg: null,
        }],
        bcast_host: "127.0.0.1",
        bcast_port: 8888,
        record_evidence: true,
        validation_enabled: true,
        is_locked: false,
      });
      this.isNewDraft = true;
    }
  }

  discardDraft() {
    this.setDraft(null);
    this.isNewDraft = false;
  }

  async commitDraft() {
    if (!this.draft || !this.isDraftValid) return;
    try {
      const created = await api.createProfile($state.snapshot(this.draft));
      await this.loadProfiles();
      const suffix = this.applyActiveProfile(created.profile);
      this.setDraft(null);
      this.managerOpen = false;
      this.announceProfile("Profile created", created, suffix);
    } catch (e: any) {
      toasts.pushToast("error", `Create failed: ${e}`);
    }
  }

  /** The backend migrates, dedupes and words collisions in `warning`; this only shows the outcome. */
  async importProfileFromJson(text: string) {
    try {
      const imported = await api.importProfile(text);
      await this.loadProfiles();
      const suffix = this.applyActiveProfile(imported.profile);
      this.managerOpen = false;
      this.announceProfile("Imported profile", imported, suffix);
    } catch (e: any) {
      toasts.pushToast("error", `Import failed: ${e}`);
    }
  }

  /** Writes a named file and shows it in the file manager. */
  async exportProfile(id: string) {
    let path: string;
    try {
      path = await api.exportProfile(id);
    } catch (e: any) {
      toasts.pushToast("error", `Export failed: ${e}`);
      return;
    }
    toasts.pushToast("info", `Profile exported to ${path}`);
    try {
      await api.revealProfileExport(path);
    } catch (e: any) {
      toasts.pushToast("warn", `Cannot show the file: ${e}`);
    }
  }
}

export const profiles = new Profiles();
