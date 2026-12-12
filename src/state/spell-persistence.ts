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
  let timer: ReturnType<typeof setTimeout> | undefined;

  const save = () => {
    if (!hydrated) return;
    saveSpells(JSON.stringify(useAppStore.getState().spells)).catch(() => {});
  };

  const scheduleSave = () => {
    if (!hydrated) return;
    if (timer) clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      save();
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
  };

  void hydrate();
}
