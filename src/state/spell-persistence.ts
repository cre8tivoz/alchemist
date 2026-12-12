import { loadSpells, saveSpells } from "@/lib/tauri";
import { useAppStore, type Spell } from "./app-store";

const SAVE_DELAY_MS = 200;

let started = false;

/**
 * Load spells from disk once, then write every later change back to disk.
 *
 * This runs outside the Spells screen on purpose: a spell saved from the
 * workspace must reach disk even if the user never opens Spells. An empty list
 * is saved too, so deleting every spell sticks.
 */
export function initSpellPersistence() {
  if (started) return;
  started = true;

  let hydrated = false;
  // A change can arrive before the saved list is read. Keep it and write the
  // merged list once hydration finishes, or the change stays in memory only.
  let changedBeforeHydration = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const saveNow = () => {
    if (timer) {
      clearTimeout(timer);
      timer = undefined;
    }
    return saveSpells(JSON.stringify(useAppStore.getState().spells)).catch(() => {});
  };

  const scheduleSave = () => {
    if (!hydrated) {
      changedBeforeHydration = true;
      return;
    }
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      void saveNow();
    }, SAVE_DELAY_MS);
  };

  useAppStore.subscribe((state, prevState) => {
    if (state.spells !== prevState.spells) scheduleSave();
  });

  const hydrate = async () => {
    try {
      const raw = await loadSpells();
      const parsed: unknown = JSON.parse(raw);
      if (Array.isArray(parsed) && parsed.length > 0) {
        const existingIds = new Set(useAppStore.getState().spells.map((s) => s.id));
        const missing = (parsed as Spell[]).filter(
          (spell) => spell?.id && !existingIds.has(spell.id)
        );
        if (missing.length > 0) {
          useAppStore.setState((state) => ({ spells: [...missing, ...state.spells] }));
        }
      }
    } catch {
      // No saved spells yet.
    }
    hydrated = true;
    if (changedBeforeHydration) {
      changedBeforeHydration = false;
      void saveNow();
    }
  };

  void hydrate();

  // A change made less than one debounce before the window closes would be
  // lost. Hold the close, write the pending change, then close.
  void (async () => {
    try {
      const { getCurrentWindow } = await import("@tauri-apps/api/window");
      const win = getCurrentWindow();
      await win.onCloseRequested(async (event) => {
        if (!timer) return;
        event.preventDefault();
        await saveNow();
        await win.destroy();
      });
    } catch {
      // Not running in Tauri, for example in a browser preview.
    }
  })();
}
