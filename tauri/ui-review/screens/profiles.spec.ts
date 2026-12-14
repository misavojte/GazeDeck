import { test, expect, watchMock, open, floatStack, managerRow, switchTo, reloadApp, sessionsTab, startButton, stopButton } from "./gui";
import type { Locator, Page } from "@playwright/test";
import { settle, withMotion } from "../capture";
import { paintOne, contrast, composite, opacityProduct } from "./paint";
import * as fx from "../fixtures";
import { freshProfile, threeStudies } from "../fixtures";

/** Stop adds the closed P15's row, whose app next label is P16. */
const STOP_LISTS_P16 = { stopListsRecording: true, closedNextLabel: "P16" };

/** One animation seen while `act` ran (CSS or Svelte's Web Animations). */
interface MotionSeen {
  kind: string;
  name: string;
  /** Active duration in ms (Infinity for an infinite one). */
  duration: number;
  backdrop: boolean;
  box: boolean;
  toast: boolean;
}

/** Every animation and transition the page starts while `act` runs, under
 *  reduced motion with the no-motion style lifted. Taken on each DOM change
 *  (before the first frame, while a 0.01 ms animation still exists) and each
 *  frame. */
async function motionDuring(page: Page, act: () => Promise<void>): Promise<MotionSeen[]> {
  return withMotion(page, async () => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.evaluate(() => {
      const seen = new Set<Animation>();
      const log: MotionSeen[] = [];
      const take = () => {
        for (const a of document.getAnimations()) {
          if (seen.has(a)) continue;
          seen.add(a);
          const kind = a.constructor.name;
          const t = (a.effect as KeyframeEffect | null)?.target ?? null;
          const name = kind === "CSSAnimation" ? (a as CSSAnimation).animationName : kind === "CSSTransition" ? (a as CSSTransition).transitionProperty : a.id;
          log.push({
            kind,
            name,
            duration: Number(a.effect?.getComputedTiming().activeDuration ?? NaN),
            backdrop: (a.effect as KeyframeEffect | null)?.pseudoElement === "::backdrop",
            box: !!t && t.tagName === "DIALOG" && (a.effect as KeyframeEffect | null)?.pseudoElement == null,
            toast: !!t && t.closest("[data-toast]") !== null,
          });
        }
      };
      const mo = new MutationObserver(take);
      mo.observe(document.body, { subtree: true, childList: true, attributes: true });
      let on = true;
      const frame = () => {
        take();
        if (on) requestAnimationFrame(frame);
      };
      requestAnimationFrame(frame);
      (window as unknown as { __motionStop: () => MotionSeen[] }).__motionStop = () => {
        on = false;
        mo.disconnect();
        take();
        return log;
      };
    });
    await act();
    await page.waitForTimeout(300);
    return page.evaluate(() => (window as unknown as { __motionStop: () => MotionSeen[] }).__motionStop());
  });
}

/** The inspector of one profile: the dialog whose heading is its name. */
const inspectorOf = (page: Page, profile: string) =>
  page.getByRole("dialog", { name: "Profile details" }).filter({ has: page.getByRole("heading", { name: profile, exact: true }) });

test("profile dialogs", async ({ page }) => {
  const { backend, cap } = await open(page);
  watchMock(backend);
  const active = fx.profileReading.name;
  const chip = page.getByRole("banner").getByTitle("Switch study");
  const manager = page.getByRole("dialog", { name: "Study profile picker" });
  const dialogs = page.getByRole("dialog");
  const viewDetails = (profile: string) => managerRow(page, profile).getByRole("button", { name: "View details", exact: true });
  await expect(chip).toContainText(active);

  // Under reduced motion the dialog backdrop's fade, a toast's slide and
  // every CSS transition end within 1 ms (app.css); Svelte's own transitions
  // stay finite and short.
  const seen = await motionDuring(page, async () => {
    await backend.emit("device:log", { device_id: 0, level: "WARN", message: "motion probe", topic: "general" });
    await page.locator("[data-profile-chip]").click();
  });
  const css = seen.filter((m) => m.kind === "CSSAnimation" || m.kind === "CSSTransition");
  expect(css.filter((m) => m.kind === "CSSAnimation" && m.backdrop).length, "the modal backdrop's CSS animation was seen").toBeGreaterThan(0);
  expect(css.filter((m) => m.kind === "CSSAnimation" && m.box).length, "the modal box's CSS animation was seen").toBeGreaterThan(0);
  expect(css.filter((m) => m.kind === "CSSAnimation" && m.toast).length, "the toast's CSS animation was seen").toBeGreaterThan(0);
  expect(css.filter((m) => !(m.duration <= 1)).map((m) => `${m.kind} ${m.name}: ${m.duration} ms`), "CSS motion under reduced motion").toEqual([]);
  expect(seen.filter((m) => !css.includes(m) && !(m.duration <= 400)).map((m) => `${m.kind} ${m.name}: ${m.duration} ms`), "Svelte transitions").toEqual([]);
  await page.keyboard.press("Escape");
  await settle(page);
  await floatStack(page).getByText("motion probe").click();
  await expect(floatStack(page).getByText("motion probe")).toHaveCount(0);

  await page.locator("[data-profile-chip]").click();
  await settle(page);
  await cap.shot("07-profile-manager", "Profile manager (chip click).", manager, { tabs: true });

  await viewDetails(active).click();
  await settle(page);
  const inspector = inspectorOf(page, active);
  await cap.shot("08-profile-inspector", "Profile inspector for the active two-surface profile.", inspector);
  await expect(inspector.getByRole("heading", { name: "Surfaces", exact: true })).toBeVisible();
  await expect(chip).toContainText(active);

  // Back returns to the manager; Escape and the close button each close
  // every dialog without reopening it. None of them selects a profile.
  await inspector.getByRole("button", { name: "Back to profiles", exact: true }).click();
  await expect(manager).toBeVisible();
  await expect(dialogs).toHaveCount(1);
  await viewDetails(active).click();
  await expect(inspector).toBeVisible();
  await page.keyboard.press("Escape");
  await settle(page);
  // Back made the manager the open dialog again, so one Escape closes it and
  // focus returns to the chip's Change button.
  await expect(dialogs, "Escape closes the manager").toHaveCount(0);
  await expect(page.locator("[data-profile-chip]"), "focus back on Change").toBeFocused();
  await expect(chip).toContainText(active);
  // Another row's details open that profile and leave the active one active.
  const pilot = fx.profilePilot.name;
  await page.locator("[data-profile-chip]").click();
  await viewDetails(pilot).click();
  await expect(inspectorOf(page, pilot)).toBeVisible();
  await expect(dialogs).toHaveCount(1);
  await inspectorOf(page, pilot).getByRole("button", { name: "Close", exact: true }).click();
  await settle(page);
  await expect(dialogs, "inspector X closes the chain").toHaveCount(0);
  await expect(page.locator("[data-profile-chip]"), "inspector X: focus back on Change").toBeFocused();
  await expect(chip).toContainText(active);
  expect(backend.count("set_active_profile"), "no inspector step selects a profile").toBe(0);

  await page.locator("[data-profile-chip]").click();
  await page.getByRole("button", { name: "New profile", exact: true }).click();
  await settle(page);
  await cap.shot("09-profile-editor-new", "Profile editor, first step of a new profile.", page.getByRole("dialog", { name: "New study profile" }), { tabs: true });
});

// View details shown at rest on every row (inspecting is the only path
// to Delete); the row is a container, activate its own button, the actions
// its siblings (no nested interactive).
test("profile manager: details shown at rest", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  await page.locator("[data-profile-chip]").click();
  const manager = page.getByRole("dialog", { name: "Study profile picker" });
  await expect(manager).toBeVisible();
  await settle(page);
  const entries = manager.locator("[data-profile-entry]");
  const n = await entries.count();
  expect(n, "two or more rows").toBeGreaterThanOrEqual(2);
  // No nested interactive: the activate button holds no button.
  await expect(manager.getByTestId("profile-row").locator("button, [role=button], [tabindex]")).toHaveCount(0);

  /** View details' icon vs what is painted under it: the activate button's
   *  fill (a sibling, so not in `under`), then the icon button's own fill. */
  const details = (row: Locator) => row.getByRole("button", { name: "View details", exact: true });
  const iconContrast = async (row: Locator) => {
    const act = await paintOne(row.getByTestId("profile-row"));
    const icon = await paintOne(details(row));
    const rowFill = composite(act.bg, act.under);
    return contrast(icon.fg, composite(icon.bg, rowFill));
  };
  const opacity = (row: Locator) => opacityProduct(details(row));
  const check = async (row: Locator, state: string) => {
    await settle(page, 200);
    expect(await opacity(row), `${state}: View details opacity product`).toBe(1);
    expect(await iconContrast(row), `${state}: View details icon contrast`).toBeGreaterThanOrEqual(3);
  };
  const activeRow = managerRow(page, fx.profileReading.name);
  const otherRow = managerRow(page, fx.profilePilot.name);
  await expect(activeRow.getByTestId("profile-row")).toHaveAttribute("aria-current", "true");

  // At rest: every row, the active (SELECTED) one included.
  await page.mouse.move(0, 0);
  for (let i = 0; i < n; i++) await check(entries.nth(i), `row ${i} at rest`);
  await check(activeRow, "active row at rest");
  // Hovered: over the name, then with the pointer on the icon itself.
  await otherRow.getByText(fx.profilePilot.name, { exact: true }).hover();
  await check(otherRow, "row hovered");
  const fillOf = async () => (await paintOne(otherRow.getByTestId("profile-row"))).bg;
  const hoverFill = await fillOf();
  await details(otherRow).hover();
  await check(otherRow, "pointer on View details");
  expect(await fillOf(), "row fill holds with the pointer on the actions").toEqual(hoverFill);
  // Focused (keyboard).
  await page.mouse.move(0, 0);
  await otherRow.getByTestId("profile-row").focus();
  await check(otherRow, "row focused");

  // Export and Duplicate revealed on hover or focus; tab order activate, Export, Duplicate, View details.
  const reveal = (row: Locator) => opacityProduct(row.getByRole("button", { name: "Export", exact: true }));
  expect(await reveal(otherRow), "Export shown while the row has focus").toBe(1);
  const order: string[] = [];
  for (let k = 0; k < 3; k++) {
    await page.keyboard.press("Tab");
    order.push(await page.evaluate(() => document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.textContent?.trim() ?? ""));
  }
  expect(order, "tab order after the activate button").toEqual(["Export", "Duplicate", "View details"]);
  await page.mouse.move(0, 0);
  await page.locator("body").evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
  await settle(page, 300);
  expect(await reveal(otherRow), "Export hidden at rest").toBe(0);

  // An action click never activates; a click in the overlay's gap does.
  await details(otherRow).click();
  await settle(page);
  await expect(page.getByRole("dialog", { name: "Profile details" })).toBeVisible();
  expect(backend.count("set_active_profile"), "View details does not activate").toBe(0);
  await page.getByRole("dialog", { name: "Profile details" }).getByRole("button", { name: "Back to profiles", exact: true }).click();
  await expect(manager).toBeVisible();
  await settle(page);
  await expect(activeRow.getByTestId("profile-row"), "View details on another row keeps the active one").toHaveAttribute("aria-current", "true");
  const icon = (await details(otherRow).boundingBox())!;
  const rowBox = (await otherRow.boundingBox())!;
  expect(icon.y - rowBox.y, "a gap above the icon").toBeGreaterThan(3);
  await page.mouse.click(icon.x + icon.width / 2, rowBox.y + 2);
  await settle(page);
  expect(backend.count("set_active_profile"), "a click in the actions' gap activates the row").toBe(1);
});

// The editor's Validation step holds two Notice panels: the standing
// "mark them physically" note and the confirm before validation moves.
test("profile editor validation step", async ({ page }) => {
  const { backend, cap } = await open(page);
  watchMock(backend);
  await page.locator("[data-profile-chip]").click();
  await managerRow(page, fx.profileReading.name).getByRole("button", { name: "Duplicate", exact: true }).click();
  await settle(page);
  const editor = page.getByRole("dialog").filter({ has: page.getByRole("button", { name: "Next" }) });
  for (let i = 0; i < 3; i++) await editor.getByRole("button", { name: "Next" }).click();
  await expect(editor.getByRole("heading", { name: "Validation targets" })).toBeVisible();
  const mark = editor.locator("[data-notice]").filter({ hasText: "Mark these points on the real surface" });
  await expect(mark).toHaveAttribute("data-tone", "warn");
  await editor.getByRole("radio", { checked: false }).first().click();
  await settle(page);
  const confirm = editor.locator("[data-notice]").filter({ hasText: /^\s*Move validation to/ });
  await expect(confirm).toHaveAttribute("data-tone", "warn");
  // The confirm is the one toned button (warn action), Keep an
  // achromatic secondary; the pane header reads on the pane fill.
  const move = confirm.getByRole("button", { name: "Move validation", exact: true });
  const keep = confirm.getByRole("button", { name: "Keep it where it is", exact: true });
  await expect(move).toHaveAttribute("data-tone", "warn");
  await expect(move).toHaveAttribute("data-tone-role", "action");
  await expect(keep).not.toHaveAttribute("data-tone", /.+/);
  const textContrast = async (loc: Locator) => {
    const p = await paintOne(loc);
    return contrast(p.fg, composite(p.bg, p.under));
  };
  await page.mouse.move(0, 0);
  await settle(page, 150);
  expect(await textContrast(move), "Move validation text at rest").toBeGreaterThanOrEqual(4.5);
  await move.hover();
  await settle(page, 150);
  expect(await textContrast(move), "Move validation text hovered").toBeGreaterThanOrEqual(4.5);
  await page.mouse.move(0, 0);
  const header = editor.getByText(/^\s*Preview ·/);
  await expect(header).toBeVisible();
  expect(await textContrast(header), "preview pane header on the pane fill").toBeGreaterThanOrEqual(4.5);
  await cap.shot("09b-profile-editor-validation", "Profile editor, Validation step: confirm before validation moves to another surface, preview pane beside.", confirm, { tabs: true });

  // Keep closes the notice and changes nothing.
  const checkedBefore = await editor.getByRole("radio", { checked: true }).getAttribute("aria-label");
  await keep.click();
  await settle(page);
  await expect(confirm).toHaveCount(0);
  expect(await editor.getByRole("radio", { checked: true }).getAttribute("aria-label"), "Keep leaves the validation surface").toBe(checkedBefore);
  // Move moves the validation surface and drops the old targets.
  await editor.getByRole("radio", { checked: false }).first().click();
  await settle(page);
  const losing = (await confirm.textContent()) ?? "";
  expect(losing, "the notice names the targets it removes").toMatch(/will be removed/);
  await move.click();
  await settle(page);
  await expect(confirm).toHaveCount(0);
  expect(await editor.getByRole("radio", { checked: true }).getAttribute("aria-label"), "Move switches the validation surface").not.toBe(checkedBefore);
  // The saved profile holds targets on the new validation surface only: the old one's are gone.
  const checkedIndex = () => editor.getByRole("radio").evaluateAll((rs) => rs.findIndex((r) => (r as HTMLInputElement).checked));
  const movedTo = await checkedIndex();
  // Next turns into Create profile on the last step: hold the dialog by Back.
  const last = page.getByRole("dialog").filter({ has: page.getByRole("button", { name: "Back", exact: true }) });
  for (let i = 0; i < 6 && (await last.getByRole("button", { name: "Next" }).isVisible()); i++) {
    await last.getByRole("button", { name: "Next" }).click();
    await settle(page, 200);
  }
  await last.getByRole("button", { name: "Create profile" }).click();
  await settle(page, 400);
  const saved = backend.calls.find((c) => c.cmd === "create_profile")?.args.profile as { surfaces: { validation_targets?: unknown[] }[] } | undefined;
  expect(saved, "the duplicate is saved").toBeDefined();
  const withTargets = saved!.surfaces.flatMap((sf, i) => ((sf.validation_targets?.length ?? 0) > 0 ? [i] : []));
  expect(withTargets, "only the moved-to surface keeps validation targets").toEqual([movedTo]);
});

test("profile switch follows the study", async ({ page }) => {
  const { backend, cap } = await open(page, threeStudies(STOP_LISTS_P16));
  watchMock(backend);
  const name = page.locator("#session-id-input");
  const toasts = floatStack(page).filter({ hasText: "Switched to profile" });
  await expect(name).toHaveValue("P15");

  // Typed away and back to the seed: still the app's.
  await name.fill("P99");
  await name.fill("P15");

  // An app-filled label follows the study, and the toast says so.
  await switchTo(page, fx.profilePilot.name);
  await expect(name).toHaveValue("P04");
  await expect(toasts).toContainText(`Switched to profile "${fx.profilePilot.name}", next session P04`);
  await switchTo(page, fx.profileReading.name);
  await expect(name).toHaveValue("P15");

  // Re-selecting the active profile changes nothing.
  await switchTo(page, fx.profileReading.name);
  await expect(name).toHaveValue("P15");

  // No numbered recording: the label is emptied, never another study's.
  await switchTo(page, freshProfile.name);
  await expect(name).toHaveValue("");
  await expect(page.getByText("Enter session name")).toBeVisible();
  await expect(page.getByRole("button", { name: /Start recording/ })).toBeDisabled();

  // A typed label is the operator's: it survives A to B to A.
  await name.fill("Pilot-X");
  await switchTo(page, fx.profilePilot.name);
  await expect(name).toHaveValue("Pilot-X");
  // A label the switch left alone gets no "next session" suffix.
  // Counted once, not polled: a polled zero passes when the toast times out.
  expect(await toasts.filter({ hasText: "next session Pilot-X" }).count()).toBe(0);
  await switchTo(page, freshProfile.name);
  await expect(name).toHaveValue("Pilot-X");
  // So does a field the operator cleared.
  await name.fill("");
  await switchTo(page, fx.profilePilot.name);
  await expect(name).toHaveValue("");

  // From the summary: the new study's start screen with its own seed, not
  // the label just recorded (typed by the operator) nor its bump, and
  // nothing of the old summary.
  await switchTo(page, fx.profileReading.name);
  await expect(name).toHaveValue("");
  await name.fill("P15");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await settle(page, 600);
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await expect(page.getByRole("button", { name: /Start New Session/ })).toContainText("P16");
  await switchTo(page, fx.profilePilot.name);
  await expect(page.getByText("Session saved")).toHaveCount(0);
  await expect(page.getByText("2026-11-05_10-00-00_P15")).toHaveCount(0);
  await expect(name).toHaveValue("P04");
  await cap.shot("27-profile-switched", "Start screen after switching profile from a session summary: the new study's header and its next participant label.", page.getByRole("banner").getByText(fx.profilePilot.name, { exact: true }));
});

test("Start New Session then a profile switch reseeds", async ({ page }) => {
  const { backend } = await open(page, threeStudies(STOP_LISTS_P16));
  watchMock(backend);
  const name = page.locator("#session-id-input");
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await settle(page, 600);
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await page.getByRole("button", { name: /Start New Session/ }).click();
  await expect(name).toHaveValue("P16");
  await switchTo(page, fx.profilePilot.name);
  await expect(name).toHaveValue("P04");
});

test("launch seeds the label from the active profile", async ({ page }) => {
  // The remembered Pilot is older than Reading; the label follows Pilot.
  const { backend } = await open(page, threeStudies({ activeProfileId: fx.profilePilot.id }));
  watchMock(backend);
  await expect(page.locator("#session-id-input")).toHaveValue("P04");
});

test("a profile choice that cannot be remembered is said", async ({ page }) => {
  const { backend } = await open(page, threeStudies({ rememberFails: true }));
  watchMock(backend);
  await switchTo(page, fx.profilePilot.name);
  await expect(floatStack(page)).toContainText("the next launch may open another profile");
  await expect(page.locator("#session-id-input")).toHaveValue("P04");
});

test("a refused profile switch changes nothing", async ({ page }) => {
  const { backend } = await open(page, threeStudies({ switchRefused: true }));
  watchMock(backend);
  await switchTo(page, fx.profilePilot.name);
  await expect(floatStack(page)).toContainText("Switch failed");
  await expect(page.locator("#session-id-input")).toHaveValue("P15");
  await expect(page.getByRole("banner")).toContainText(fx.profileReading.name);
});

test("a profile change during a session start keeps the label", async ({ page }) => {
  // The active profile changes under a start (another client chose Pilot):
  // the start re-reads it while preparing, and the label stays the one the
  // session was started with (the recorder's reaction holds the guard).
  const { backend } = await open(page, threeStudies(STOP_LISTS_P16));
  watchMock(backend);
  await expect(page.locator("#session-id-input")).toHaveValue("P15");
  backend.s.activeProfileId = fx.profilePilot.id;
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await expect(page.getByRole("banner")).toContainText(fx.profilePilot.name);
  await expect(floatStack(page).filter({ hasText: "next session" })).toHaveCount(0);
  await settle(page, 600);
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await expect(page.getByRole("button", { name: /Start New Session/ })).toContainText("P16");
});

test("deleting the active profile", async ({ page }) => {
  const { backend } = await open(page, threeStudies());
  watchMock(backend);
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await settle(page, 600);
  await page.getByRole("button", { name: /Stop recording/ }).click();
  await expect(page.getByText("Session saved")).toBeVisible({ timeout: 10_000 });
  await page.getByRole("banner").getByRole("button").first().click();
  await settle(page);
  const row = managerRow(page, fx.profileReading.name);
  await row.hover();
  await row.getByRole("button", { name: "View details" }).click();
  await settle(page);
  await page.getByRole("button", { name: "Delete profile" }).click();
  await page.getByRole("button", { name: "Confirm delete" }).click();
  await settle(page, 400);
  await page.keyboard.press("Escape");
  await settle(page, 400);
  await expect(page.getByRole("banner")).toContainText("No profile");
  await expect(page.getByText("Session saved")).toHaveCount(0);
  // The next study's own seed, not the deleted one's bump.
  await switchTo(page, fx.profilePilot.name);
  await expect(page.locator("#session-id-input")).toHaveValue("P04");
});

/** Change (unless the picker is open), then New profile: the editor on step 1. */
async function newProfile(page: Page) {
  if (!(await page.getByRole("dialog", { name: "Study profile picker" }).isVisible())) {
    await page.locator("[data-profile-chip]").click();
    await settle(page);
  }
  await page.getByRole("button", { name: "New profile", exact: true }).click();
  await settle(page);
  return page.getByRole("dialog", { name: "New study profile" });
}

/** Next until the Tags step (step 3), from step 1 with a name typed. */
async function toTagsStep(page: Page, editor: Locator) {
  await editor.getByRole("button", { name: "Next" }).click();
  await editor.getByRole("button", { name: "Next" }).click();
  await settle(page, 200);
  await expect(editor.getByRole("heading", { name: "Tag layout" })).toBeVisible();
}

// The wizard outlives its steps and its opens, as the modal's own state
// did. Within one open every input survives a step change; Cancel resets the
// step, the tag mode and the selection, and keeps the generator choice.
test("profile editor inputs survive a step change", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  const editor = await newProfile(page);
  await editor.getByLabel(/name/i).first().fill("Inputs study");
  await toTagsStep(page, editor);
  await editor.getByRole("combobox").selectOption("6");
  await editor.getByRole("button", { name: "Generate", exact: true }).click();
  await expect(editor.getByRole("button", { name: "Remove tag" })).toHaveCount(6);
  await editor.getByRole("button", { name: "Manual", exact: true }).click();
  // The ID is re-derived on entering the step (past this surface's own IDs:
  // 6 after 0..5); X and Size are what the operator typed.
  await editor.getByLabel("ID", { exact: true }).fill("6");
  await editor.getByLabel("X (mm)", { exact: true }).fill("12.5");
  await editor.getByLabel("Size (mm)", { exact: true }).fill("30");

  await editor.getByRole("button", { name: "Next" }).click();
  await expect(editor.getByRole("heading", { name: "Validation targets" })).toBeVisible();
  await editor.getByRole("button", { name: "Back", exact: true }).click();
  await expect(editor.getByRole("heading", { name: "Tag layout" })).toBeVisible();
  await expect(editor.getByRole("button", { name: "Remove tag" })).toHaveCount(6);
  await expect(editor.getByLabel("ID", { exact: true }), "manual mode kept").toHaveValue("6");
  await expect(editor.getByLabel("X (mm)", { exact: true })).toHaveValue("12.5");
  await expect(editor.getByLabel("Size (mm)", { exact: true })).toHaveValue("30");
  await editor.getByRole("button", { name: "Auto generate", exact: true }).click();
  await expect(editor.getByRole("combobox")).toHaveValue("6");

  await editor.getByRole("button", { name: "Manual", exact: true }).click();
  await editor.getByRole("button", { name: "Cancel", exact: true }).click();
  await editor.getByRole("button", { name: "Discard draft", exact: true }).click();
  await settle(page);
  await expect(editor).toHaveCount(0);
  const again = await newProfile(page);
  await expect(again.getByRole("heading", { name: "Name your profile" }), "a new open starts on step 1").toBeVisible();
  await again.getByLabel(/name/i).first().fill("Second study");
  await toTagsStep(page, again);
  await expect(again.getByRole("combobox"), "tag mode back to auto, generator kept").toHaveValue("6");
  await expect(again.getByLabel("X (mm)", { exact: true })).toHaveCount(0);
});

// Past step 1 Escape, a backdrop press, the X and Cancel each ask
// before the draft goes; dismissing the question keeps every input.
test("editor past step 1: every close route asks before discarding", async ({ page }) => {
  const { backend, cap } = await open(page);
  watchMock(backend);
  const editor = await newProfile(page);
  await editor.getByLabel(/name/i).first().fill("Kept study");
  await editor.getByRole("button", { name: "Next" }).click();
  await expect(editor.getByRole("heading", { name: "Surfaces" })).toBeVisible();
  const question = editor.getByText("Discard this draft?", { exact: true });
  const keep = editor.getByRole("button", { name: "Keep editing", exact: true });
  const next = editor.getByRole("button", { name: "Next", exact: true });
  const width = editor.getByLabel(/^Width/).first();
  const xButton = editor.getByRole("button", { name: "Close", exact: true });
  const cancel = editor.getByRole("button", { name: "Cancel", exact: true });
  const focusInside = () => editor.evaluate((d) => d.contains(document.activeElement));
  for (const how of ["Escape", "backdrop", "X", "Cancel"] as const) {
    await width.focus();
    if (how === "Escape") await page.keyboard.press("Escape");
    else if (how === "backdrop") await page.mouse.click(2, 2);
    else if (how === "X") await xButton.click();
    else await cancel.click();
    await settle(page, 100);
    await expect(editor, `${how}: editor stays open`).toBeVisible();
    await expect(question, `${how}: the question shows`).toBeVisible();
    await expect(keep, `${how}: focus on Keep editing`).toBeFocused();
    await expect(keep).toHaveAccessibleDescription("Discard this draft?");
    await expect(next, `${how}: the bar replaces the footer`).toHaveCount(0);
    const discard = editor.getByRole("button", { name: "Discard draft", exact: true });
    await expect(discard).toHaveAttribute("data-tone", "bad");
    if (how === "Escape") {
      await cap.shot("09c-profile-editor-discard", "Profile editor past step 1: a close request asks 'Discard this draft?' in the footer, focus on Keep editing.", question, { tabs: true });
    }
    if (how === "Escape") await page.keyboard.press("Escape");
    else if (how === "backdrop") await page.mouse.click(2, 2);
    else await keep.click();
    await settle(page, 100);
    await expect(question, `${how}: the question goes`).toHaveCount(0);
    await expect(next, `${how}: the footer is back`).toBeVisible();
    await expect(editor.getByRole("heading", { name: "Surfaces" }), `${how}: step kept`).toBeVisible();
    if (how === "Escape") await expect(width, "Escape: focus back on the field").toBeFocused();
    else if (how === "X") await expect(xButton, "X: focus back on the X").toBeFocused();
    else if (how === "Cancel") await expect(cancel, "Cancel: focus back on Cancel").toBeFocused();
    else expect(await focusInside(), "backdrop: focus inside the editor").toBe(true);
  }
  // Tab to Discard draft, then Escape: that button goes with the bar, so focus returns to the field, not the body.
  await width.focus();
  await page.keyboard.press("Escape");
  await expect(keep).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(editor.getByRole("button", { name: "Discard draft", exact: true })).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(question).toHaveCount(0);
  await expect(width, "Escape on Discard draft: focus back on the field").toBeFocused();
  // Moving to another field while the bar is up: Escape drops the question and leaves focus there.
  await width.focus();
  await page.keyboard.press("Escape");
  await expect(keep).toBeFocused();
  const surfaceName = editor.getByLabel(/^Name/).first();
  await surfaceName.click();
  await page.keyboard.press("Escape");
  await expect(question).toHaveCount(0);
  await expect(surfaceName, "focus stays on the field the operator moved to").toBeFocused();
  expect(backend.count("create_profile"), "no close route creates").toBe(0);
  await editor.getByRole("button", { name: "Back", exact: true }).click();
  await expect(editor.getByLabel(/name/i).first(), "the name survives every question").toHaveValue("Kept study");
});

// The discard question is the one destructive question on screen: it
// drops an armed Remove and a pending Move-validation notice.
test("discard question drops an armed prompt", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  let editor = await newProfile(page);
  await editor.getByLabel(/name/i).first().fill("Armed study");
  await editor.getByRole("button", { name: "Next" }).click();
  await expect(editor.getByRole("heading", { name: "Surfaces" })).toBeVisible();
  await editor.getByRole("button", { name: "+ Add surface" }).click();
  let question = editor.getByText("Discard this draft?", { exact: true });
  let keep = editor.getByRole("button", { name: "Keep editing", exact: true });
  const armed = editor.getByRole("button", { name: /^Remove(,|$)/ });
  const x2 = editor.getByRole("button", { name: "Remove Surface 2", exact: true });
  const cards = editor.getByRole("button", { name: /^Remove Surface \d$/ });
  await expect(cards).toHaveCount(2);
  await x2.click();
  await expect(armed).toBeVisible();
  await page.keyboard.press("Escape");
  await settle(page, 100);
  await expect(question).toBeVisible();
  await expect(keep).toBeFocused();
  await expect(armed, "the armed Remove is gone under the bar").toHaveCount(0);
  await expect(x2).toBeVisible();
  await keep.click();
  await settle(page, 100);
  await expect(question).toHaveCount(0);
  await expect(armed, "still not armed after Keep editing").toHaveCount(0);
  await expect(cards, "both surfaces remain").toHaveCount(2);

  // Fresh wizard on the Reading profile: pending validation move.
  await editor.getByRole("button", { name: "Cancel", exact: true }).click();
  await editor.getByRole("button", { name: "Discard draft", exact: true }).click();
  await settle(page);
  if (!(await page.getByRole("dialog", { name: "Study profile picker" }).isVisible())) {
    await page.locator("[data-profile-chip]").click();
    await settle(page);
  }
  await managerRow(page, fx.profileReading.name).getByRole("button", { name: "Duplicate", exact: true }).click();
  await settle(page);
  editor = page.getByRole("dialog").filter({ has: page.getByRole("button", { name: "Next" }) });
  question = page.getByRole("dialog").getByText("Discard this draft?", { exact: true });
  keep = page.getByRole("dialog").getByRole("button", { name: "Keep editing", exact: true });
  for (let i = 0; i < 3; i++) await editor.getByRole("button", { name: "Next" }).click();
  await expect(editor.getByRole("heading", { name: "Validation targets" })).toBeVisible();
  const radios = editor.getByRole("radio");
  const checkedIndex = () =>
    radios.evaluateAll((rs) => rs.findIndex((r) => (r as HTMLInputElement).checked || r.getAttribute("aria-checked") === "true"));
  const before = await checkedIndex();
  await editor.getByRole("radio", { checked: false }).first().click();
  await settle(page);
  const notice = editor.locator("[data-notice]").filter({ hasText: /^\s*Move validation to/ });
  await expect(notice).toBeVisible();
  await page.keyboard.press("Escape");
  await settle(page, 100);
  await expect(question).toBeVisible();
  await expect(keep).toBeFocused();
  await settle(page, 300);
  expect(await notice.count(), "the move notice is gone under the bar").toBe(0);
  await keep.click();
  await settle(page, 100);
  await expect(question).toHaveCount(0);
  await expect(notice, "still gone after Keep editing").toHaveCount(0);
  expect(await checkedIndex(), "validation stays on the original surface").toBe(before);
  expect(backend.count("create_profile")).toBe(0);
});

// A native `close` (WKWebView Escape, OS close) goes through Modal's onClose: past step 1 the
// reopen microtask must run after the question is up; at step 1 the unmount must beat it.
test("native dialog close: past step 1 refused and reopened, at step 1 closes", async ({ page }) => {
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  const { backend } = await open(page);
  watchMock(backend);
  const editor = await newProfile(page);
  await editor.getByLabel(/name/i).first().fill("Kept study");
  await editor.getByRole("button", { name: "Next" }).click();
  await expect(editor.getByRole("heading", { name: "Surfaces" })).toBeVisible();
  const question = editor.getByText("Discard this draft?", { exact: true });
  const keep = editor.getByRole("button", { name: "Keep editing", exact: true });
  const next = editor.getByRole("button", { name: "Next", exact: true });
  const nativeClose = () => page.evaluate(() => (document.querySelector('dialog[aria-label="New study profile"]') as HTMLDialogElement).close());
  const isModal = () => editor.evaluate((d) => d.matches(":modal"));

  // Refused, reopened as the topmost modal, asking, focus on Keep editing.
  await nativeClose();
  await settle(page, 100);
  await expect(editor, "refused close: editor reopens").toBeVisible();
  expect(await isModal(), "reopened as modal").toBe(true);
  await expect(question).toBeVisible();
  await expect(keep).toBeFocused();
  await expect(next).toHaveCount(0);

  // A second native close while asking = Keep editing.
  await nativeClose();
  await settle(page, 100);
  await expect(question).toHaveCount(0);
  await expect(next).toBeVisible();
  await expect(editor.getByRole("heading", { name: "Surfaces" })).toBeVisible();
  expect(await isModal()).toBe(true);
  expect(await editor.evaluate((d) => d.contains(document.activeElement)), "focus inside the editor").toBe(true);

  // Topmost: Escape reaches the editor, not the picker beneath.
  await page.keyboard.press("Escape");
  await expect(question, "Escape reaches the reopened editor").toBeVisible();
  await page.keyboard.press("Escape");
  await expect(question).toHaveCount(0);
  expect(backend.count("create_profile")).toBe(0);
  await editor.getByRole("button", { name: "Back", exact: true }).click();
  await expect(editor.getByLabel(/name/i).first(), "the name survives").toHaveValue("Kept study");

  // At a fresh step 1 a native close unmounts, never reopens.
  await editor.getByRole("button", { name: "Cancel", exact: true }).click();
  await editor.getByRole("button", { name: "Discard draft", exact: true }).click();
  await settle(page);
  const again = await newProfile(page);
  await expect(again.getByLabel(/name/i).first()).toHaveValue("");
  await nativeClose();
  await settle(page, 100);
  await expect(again, "step 1: editor gone").toHaveCount(0);
  await expect(page.locator('dialog[aria-label="New study profile"]'), "unmounted, not just closed").toHaveCount(0);
  await expect(page.getByRole("dialog", { name: "Study profile picker" })).toBeVisible();
  await expect(page.getByRole("button", { name: "New profile", exact: true }), "focus back on New profile").toBeFocused();
  await expect(page.locator("dialog[open]")).toHaveCount(1);
  const blank = await newProfile(page);
  await expect(blank.getByRole("heading", { name: "Name your profile" })).toBeVisible();
  await expect(blank.getByLabel(/name/i).first()).toHaveValue("");
  expect(errors).toEqual([]);
});

// A new profile stores no threshold of its own (core's default judges
// it); its field shows that default, generated from Rust.
test("new profile shows the core threshold default and stores none", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  const editor = await newProfile(page);
  await editor.getByLabel(/name/i).first().fill("Default threshold study");
  await toTagsStep(page, editor);
  await editor.getByRole("button", { name: "Generate", exact: true }).click();
  await editor.getByRole("button", { name: "Next" }).click();
  await settle(page, 200);
  await expect(editor.getByRole("heading", { name: "Validation targets" })).toBeVisible();
  await expect(editor.getByLabel("Accuracy threshold (°)")).toHaveValue("1.5");
  for (let i = 0; i < 4 && (await editor.getByRole("button", { name: "Next" }).isVisible()); i++) {
    await editor.getByRole("button", { name: "Next" }).click();
    await settle(page, 200);
  }
  await editor.getByRole("button", { name: "Create profile" }).click();
  await settle(page, 400);
  const saved = backend.calls.find((c) => c.cmd === "create_profile")?.args.profile as { surfaces: { validation_accuracy_threshold_deg: number | null }[] } | undefined;
  expect(saved?.surfaces.length, "a surface is created").toBeGreaterThan(0);
  for (const s of saved!.surfaces) expect(s.validation_accuracy_threshold_deg).toBeNull();
});

// A refused create leaves the editor open with the draft and every
// wizard input, and says why.
test("profile editor keeps its work when the create fails", async ({ page }) => {
  const { backend } = await open(page, { createProfileRefusal: "the profiles folder is read-only" });
  watchMock(backend);
  const editor = await newProfile(page);
  await editor.getByLabel(/name/i).first().fill("Doomed study");
  await toTagsStep(page, editor);
  await editor.getByRole("combobox").selectOption("6");
  await editor.getByRole("button", { name: "Generate", exact: true }).click();
  for (let i = 0; i < 3; i++) {
    await expect(editor.getByRole("button", { name: "Next" })).toBeEnabled();
    await editor.getByRole("button", { name: "Next" }).click();
    await settle(page, 200);
  }
  await editor.getByRole("button", { name: "Create profile" }).click();
  await settle(page, 400);
  expect(backend.count("create_profile")).toBe(1);
  await expect(page.getByRole("dialog", { name: "New study profile" })).toBeVisible();
  await expect(floatStack(page)).toContainText("Create failed");

  for (let i = 0; i < 5; i++) await editor.getByRole("button", { name: "Back", exact: true }).click();
  await expect(editor.getByLabel(/name/i).first()).toHaveValue("Doomed study");
  await toTagsStep(page, editor);
  await expect(editor.getByRole("button", { name: "Remove tag" })).toHaveCount(6);
  await expect(editor.getByRole("combobox")).toHaveValue("6");
});

// ── Folders: each action opens its own recording, never the shared root ──

// Import goes through import_profile with the file's text (the backend
// keeps the id), its warning is toasted; Export reveals a file; the editor's
// create and duplicate still go through create_profile.
test("profile import keeps the id and export reveals the file", async ({ page }) => {
  const warning = "'Reading' was already here; it is now the active profile.";
  const { backend } = await open(page, { importWarning: warning });
  watchMock(backend);
  await page.locator("[data-profile-chip]").click();
  await settle(page);
  const file = JSON.stringify({ ...fx.profilePilot, id: "study-a", name: "Imported study" });
  await page.locator('input[type="file"][accept="application/json,.json"]').setInputFiles({ name: "study.json", mimeType: "application/json", buffer: Buffer.from(file) });
  await settle(page, 600);
  const imported = backend.calls.filter((c) => c.cmd === "import_profile");
  expect(imported).toHaveLength(1);
  expect(JSON.parse(imported[0].args.json).id).toBe("study-a");
  await expect(page.getByRole("status").getByText(warning)).toBeVisible();
  expect(backend.count("create_profile")).toBe(0);

  await page.locator("[data-profile-chip]").click();
  await settle(page);
  await managerRow(page, fx.profilePilot.name).getByRole("button", { name: "Export", exact: true }).click();
  await settle(page, 400);
  const exported = backend.calls.filter((c) => c.cmd === "export_profile");
  expect(exported.map((c) => c.args.id)).toEqual([fx.profilePilot.id]);
  const revealed = backend.calls.filter((c) => c.cmd === "reveal_profile_export");
  expect(revealed.map((c) => c.args.path)).toEqual([`C:\\Users\\operator\\AppData\\Roaming\\gazedeck\\profile-exports\\${fx.profilePilot.id}.json`]);
  expect(backend.calls.filter((c) => c.cmd.startsWith("plugin:opener"))).toHaveLength(0);

  // Duplicate, then Create: create_profile, never import_profile.
  await managerRow(page, fx.profileReading.name).getByRole("button", { name: "Duplicate", exact: true }).click();
  await settle(page);
  // The editor keeps its dialog while Next turns into Create profile on the last step.
  const editor = page.getByRole("dialog").filter({ has: page.getByRole("button", { name: "Back", exact: true }) });
  for (let i = 0; i < 6 && (await editor.getByRole("button", { name: "Next" }).isVisible()); i++) {
    await editor.getByRole("button", { name: "Next" }).click();
    await settle(page, 200);
  }
  await editor.getByRole("button", { name: "Create profile" }).click();
  await settle(page, 400);
  expect(backend.count("create_profile")).toBe(1);
  expect(backend.count("import_profile")).toBe(1);

  // New profile, then Create, straight from the editor: create_profile again.
  await page.locator("[data-profile-chip]").click();
  await settle(page);
  await page.getByRole("button", { name: "New profile" }).click();
  await settle(page);
  const fresh = page.getByRole("dialog").filter({ has: page.getByRole("button", { name: "Back", exact: true }) });
  await fresh.getByLabel(/name/i).first().fill("Fresh study");
  for (let i = 0; i < 6 && (await fresh.getByRole("button", { name: "Next" }).isVisible()); i++) {
    // The tags step needs a layout: the auto layout's Generate.
    const generate = fresh.getByRole("button", { name: "Generate", exact: true });
    if (!(await fresh.getByRole("button", { name: "Next" }).isEnabled()) && (await generate.isVisible())) {
      await generate.click();
      await settle(page, 200);
    }
    await fresh.getByRole("button", { name: "Next" }).click();
    await settle(page, 200);
  }
  await fresh.getByRole("button", { name: "Create profile" }).click();
  await settle(page, 400);
  expect(backend.count("create_profile")).toBe(2);
  expect(backend.count("import_profile")).toBe(1);
});

// The first-launch empty state's JSON import also reaches import_profile.
test("profile import from the empty state keeps the id", async ({ page }) => {
  const { backend } = await open(page, { profiles: [], activeProfileId: null, recordings: [] });
  watchMock(backend);
  const file = JSON.stringify({ ...fx.profilePilot, id: "study-a", name: "Imported study" });
  await page.locator('input[type="file"][accept="application/json,.json"]').setInputFiles({ name: "study.json", mimeType: "application/json", buffer: Buffer.from(file) });
  await settle(page, 600);
  const imported = backend.calls.filter((c) => c.cmd === "import_profile");
  expect(imported.map((c) => JSON.parse(c.args.json).id)).toEqual(["study-a"]);
  expect(backend.count("create_profile")).toBe(0);
});

// The editor's sentences and gates are the app's check (`check_profile`, the mock runs the real
// `gazedeck profile check`), not a TS copy of its rules.
test("profile editor problems come from the backend check", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  const editor = await newProfile(page);
  const next = editor.getByRole("button", { name: "Next", exact: true });
  await editor.getByLabel(/name/i).first().fill("Two monitors");
  await next.click();
  await editor.getByRole("button", { name: "+ Add surface" }).click();
  await next.click();
  await expect(editor.getByRole("heading", { name: "Tag layout" })).toBeVisible();
  const card = (name: string) => editor.locator("button[aria-expanded]").filter({ hasText: name });
  // The step opens on the first surface without a usable layout.
  await expect(card("Surface 1")).toHaveAttribute("aria-expanded", "true");
  await editor.getByRole("button", { name: "Generate", exact: true }).click();
  await card("Surface 2").click();
  const startId = editor.getByLabel("Start ID", { exact: true });
  await startId.fill("0");
  await editor.getByRole("button", { name: "Generate", exact: true }).click();
  const shared = editor.getByText(/^\s*Tag 0 is on both "Surface 1" and "Surface 2"\. Each printed tag may belong to one surface only/);
  await expect(shared).toBeVisible();
  await expect(next).toBeDisabled();
  await startId.fill("10");
  await editor.getByRole("button", { name: "Generate", exact: true }).click();
  await expect(shared).toHaveCount(0);
  await expect(next).toBeEnabled();
  expect(backend.count("check_profile")).toBeGreaterThan(0);
});

// A draft that does not read as a profile (an emptied number, a port past 65535) is answered
// with its field's sentence; Next and Create stay shut until the value is back.
test("profile editor blocks a draft the check cannot read", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  const editor = await newProfile(page);
  const next = editor.getByRole("button", { name: "Next", exact: true });
  await editor.getByLabel(/name/i).first().fill("Unreadable study");
  await next.click();
  const width = editor.getByLabel(/^Width/).first();
  await width.fill("");
  const sizeSentence = editor.getByText("Surface 1: width must be more than 0 mm.", { exact: true });
  await expect(sizeSentence).toBeVisible();
  await expect(next).toBeDisabled();
  await width.fill("297");
  await expect(sizeSentence).toHaveCount(0);
  await expect(next).toBeEnabled();
  await next.click();
  await editor.getByRole("button", { name: "Generate", exact: true }).click();
  for (let i = 0; i < 3; i++) {
    await expect(next).toBeEnabled();
    await next.click();
  }
  const create = editor.getByRole("button", { name: "Create profile" });
  const port = editor.getByLabel("Port", { exact: true });
  const portSentence = editor.getByText("Port must be between 1024 and 65535.", { exact: true });
  for (const value of ["70000", ""]) {
    await port.fill(value);
    await expect(portSentence, `port ${value || "emptied"}`).toBeVisible();
    await expect(create).toBeDisabled();
  }
  await port.fill("9000");
  await expect(portSentence).toHaveCount(0);
  await expect(create).toBeEnabled();
  expect(backend.count("create_profile")).toBe(0);
});

const LOCK_REASON = "The profile cannot change while a session runs.";
const SWITCHING_REASON = "A profile switch is finishing.";

function chipOf(page: Page) {
  return page.locator("[data-profile-chip]");
}

test("the profile chip is blocked while a session starts", async ({ page }) => {
  const { backend } = await open(page, threeStudies({ activationDelayMs: 4000 }));
  watchMock(backend);
  const chip = chipOf(page);
  const manager = page.getByRole("dialog");

  // Preparing, no device active yet.
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(chip).toHaveAttribute("aria-disabled", "true");
  await expect(chip).toHaveAccessibleDescription(LOCK_REASON);
  await chip.click({ force: true });
  await expect(manager).toHaveCount(0);

  // Cancel frees it.
  await page.getByRole("button", { name: /Cancel/ }).click();
  await expect(chip).not.toHaveAttribute("aria-disabled", "true", { timeout: 10_000 });
  await chip.click();
  await expect(manager).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(manager).toHaveCount(0);

  // A start that fails frees it.
  backend.s.activationDelayMs = 0;
  backend.s.startSessionRefusal = "no gaze within 30 s: ui-review mock";
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect(floatStack(page)).toContainText("Session start failed");
  await expect(chip).not.toHaveAttribute("aria-disabled", "true", { timeout: 10_000 });
  await chip.click();
  await expect(manager).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(manager).toHaveCount(0);

  // The post-start reloads pending: the lock holds until the live screen.
  backend.s.activeProfileReplyDelayMs = 3000;
  await page.getByRole("button", { name: /Start recording/ }).click();
  await expect.poll(() => backend.count("start_session")).toBeGreaterThanOrEqual(3);
  await chip.click({ force: true });
  await expect(manager).toHaveCount(0);
  await expect(chip).toHaveAttribute("aria-disabled", "true");
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await expect(chip).toHaveAttribute("aria-disabled", "true");
});

/** The Analyse tab's reason while a session runs. */
const ANALYSE_LOCK = "Waits until the session stops: it would slow live tracking.";

// Activation outlasts the reload by far: the start is still in flight, no device active, when the page is back.
test("a reload mid-start keeps the profile chip and Analyse locked", async ({ page }) => {
  const { backend } = await open(page, threeStudies({ activationDelayMs: 10_000 }));
  watchMock(backend);
  const chip = chipOf(page);
  await startButton(page).click();
  await expect(chip).toHaveAttribute("aria-disabled", "true");

  await reloadApp(page);
  await expect(chip).toHaveAttribute("aria-disabled", "true");
  await expect(chip).toHaveAccessibleDescription(LOCK_REASON);
  await expect(sessionsTab(page)).toHaveAttribute("aria-disabled", "true");
  await expect(sessionsTab(page)).toHaveAccessibleDescription(ANALYSE_LOCK);
  await expect(startButton(page)).toHaveCount(0);
  expect(backend.count("start_session")).toBe(1);

  // The start fails: the next status read frees all three.
  backend.failStart();
  await expect(chip).not.toHaveAttribute("aria-disabled", "true", { timeout: 3000 });
  await expect(startButton(page)).toBeVisible({ timeout: 3000 });
  await expect(sessionsTab(page)).not.toHaveAttribute("aria-disabled", "true", { timeout: 3000 });
});

test("Stop after a reload mid-start ends the start and Start works again", async ({ page }) => {
  const { backend } = await open(page, threeStudies({ activationDelayMs: 10_000 }));
  watchMock(backend);
  const chip = chipOf(page);
  await startButton(page).click();
  await expect(chip).toHaveAttribute("aria-disabled", "true");

  await reloadApp(page);
  await expect(stopButton(page)).toBeVisible();
  await expect(startButton(page)).toHaveCount(0);
  await stopButton(page).click();
  await expect(startButton(page)).toBeVisible({ timeout: 3000 });
  await expect(chip).not.toHaveAttribute("aria-disabled", "true");
  await expect(page.getByText("Session saved")).toHaveCount(0);

  backend.s.activationDelayMs = 0;
  await startButton(page).click();
  await expect.poll(() => backend.count("start_session")).toBe(2);
  await expect(page.getByRole("button", { name: /Stop recording/ })).toBeVisible({ timeout: 20_000 });
  await expect(floatStack(page).getByText(/already starting/)).toHaveCount(0);
});

test("a pending profile switch blocks a second one", async ({ page }) => {
  const { backend } = await open(page, threeStudies({ switchReplyDelayMs: 2500 }));
  watchMock(backend);
  const chip = chipOf(page);
  await expect(page.locator("#session-id-input")).toHaveValue("P15");
  await chip.click();
  await page.getByRole("dialog").getByText(fx.profilePilot.name, { exact: true }).click();
  await expect(chip).toHaveAttribute("aria-disabled", "true");
  await expect(chip).toHaveAccessibleDescription(SWITCHING_REASON);
  await chip.click({ force: true });
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(backend.count("set_active_profile"), "no second request").toBe(1);
  await expect(chip).not.toHaveAttribute("aria-disabled", "true", { timeout: 10_000 });
  await expect(floatStack(page)).not.toContainText("Switch failed");
  await expect(chip).toContainText(fx.profilePilot.name);
  expect(backend.s.activeProfileId).toBe(fx.profilePilot.id);
  await expect(page.locator("#session-id-input")).toHaveValue("P04");
});

test("start waits out a pending profile switch", async ({ page }) => {
  // No consumer: a warn check present throughout.
  const { backend } = await open(page, threeStudies({ switchReplyDelayMs: 12000, broadcaster: fx.broadcasterIdle }));
  watchMock(backend);
  const start = page.getByRole("button", { name: /Start recording/ });
  const chip = chipOf(page);
  await expect(page.locator("#session-id-input")).toHaveValue("P15");
  // The readiness reply is cached per facts: a changed and restored label asks again, slowly.
  backend.s.checkStartDelayMs = 8000;
  await page.locator("#session-id-input").fill("P99");
  await page.locator("#session-id-input").fill("P15");

  // A switch chosen while Start awaits its readiness check.
  await start.click();
  await chip.click();
  await page.getByRole("dialog").getByText(fx.profilePilot.name, { exact: true }).click();
  await settle(page, 9000);
  expect(backend.count("start_session"), "Start did not run under the switch").toBe(0);
  await expect(chip).not.toHaveAttribute("aria-disabled", "true", { timeout: 20_000 });
  await expect(page.locator("#session-id-input")).toHaveValue("P04");
  await expect(page.locator("#start-attention"), "warn line before the switch").toBeVisible();

  // Start pressed while a switch is pending.
  backend.s.checkStartDelayMs = 0;
  await chip.click();
  await page.getByRole("dialog").getByText(fx.profileReading.name, { exact: true }).click();
  await expect(page.locator("#start-attention"), "no warn line during the switch").toHaveCount(0);
  await start.click({ force: true });
  await settle(page, 500);
  expect(backend.count("start_session"), "Start refused during the switch").toBe(0);
  await expect(chip).not.toHaveAttribute("aria-disabled", "true", { timeout: 20_000 });
  await expect(page.locator("#session-id-input")).toHaveValue("P15");
});

// Start during a pending switch says why it waits instead of doing nothing.
test("start is blocked with a reason while a profile switch is pending", async ({ page }) => {
  const { backend } = await open(page, threeStudies());
  watchMock(backend);
  const start = page.getByRole("button", { name: /Start recording/ });
  await expect(start).not.toHaveAttribute("aria-disabled", "true", { timeout: 10_000 });
  backend.held.add("set_active_profile");
  await chipOf(page).click();
  await page.getByRole("dialog").getByText(fx.profilePilot.name, { exact: true }).click();
  await expect.poll(() => backend.count("set_active_profile")).toBe(1);
  await expect(start).toHaveAttribute("aria-disabled", "true");
  await expect(start).toHaveAccessibleDescription(SWITCHING_REASON);
  await expect(page.getByText(SWITCHING_REASON, { exact: true }).first()).toBeVisible();
  await start.click({ force: true });
  await settle(page, 500);
  expect(backend.count("start_session"), "no start under the switch").toBe(0);
  backend.release("set_active_profile");
  await expect(start).not.toHaveAttribute("aria-disabled", "true", { timeout: 10_000 });
  await start.click();
  await expect.poll(() => backend.count("start_session")).toBe(1);
  expect(backend.s.activeProfileId, "starts under the new profile").toBe(fx.profilePilot.id);
});

// The study switch panel and the warn Notice it flips to share one inset: label and switch stay under the pointer.
test("StudySwitch flip keeps label and switch in place", async ({ page }) => {
  const { backend } = await open(page);
  watchMock(backend);
  await page.locator("[data-profile-chip]").click();
  await managerRow(page, fx.profileReading.name).getByRole("button", { name: "Duplicate", exact: true }).click();
  await settle(page);
  const editor = page.getByRole("dialog").filter({ has: page.getByRole("button", { name: "Next" }) });
  for (let i = 0; i < 3; i++) await editor.getByRole("button", { name: "Next" }).click();
  await expect(editor.getByRole("heading", { name: "Validation targets" })).toBeVisible();
  const input = editor.getByTestId("validation-enabled");
  const row = editor.locator("label:has([data-testid=validation-enabled])");
  const xs = async () => ({
    label: (await row.locator(":scope > span").first().boundingBox())!.x,
    switch: (await row.locator(":scope > span[aria-hidden]").boundingBox())!.x,
  });
  await expect(input).toBeChecked();
  const on = await xs();
  await input.evaluate((e) => (e as HTMLInputElement).click());
  await expect(editor.getByTestId("validation-off")).toBeVisible();
  const off = await xs();
  expect(Math.abs(off.label - on.label), `label x on ${on.label}, off ${off.label}`).toBeLessThanOrEqual(0.5);
  expect(Math.abs(off.switch - on.switch), `switch x on ${on.switch}, off ${off.switch}`).toBeLessThanOrEqual(0.5);
});
