import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Spell } from "@/state/app-store";

function spell(id: string, name: string): Spell {
  return {
    id,
    name,
    description: "",
    sql: "SELECT 1",
    mode: "sql",
    createdAt: "2026-12-23T00:00:00.000Z",
    updatedAt: "2026-12-23T00:00:00.000Z",
    tags: [],
  };
}

beforeEach(() => {
  vi.resetModules();
  vi.useFakeTimers();
});

afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.doUnmock("@/lib/tauri");
  vi.doUnmock("@tauri-apps/api/window");
});

describe("spell persistence", () => {
  it("hydrates saved spells and saves later changes after the delay", async () => {
    const saved = spell("saved-1", "Saved spell");
    const loadSpells = vi.fn().mockResolvedValue(JSON.stringify([saved]));
    const saveSpells = vi.fn().mockResolvedValue(undefined);
    vi.doMock("@/lib/tauri", () => ({ loadSpells, saveSpells }));
    vi.doMock("@tauri-apps/api/window", () => ({
      getCurrentWindow: () => ({
        onCloseRequested: vi.fn().mockResolvedValue(vi.fn()),
        destroy: vi.fn().mockResolvedValue(undefined),
      }),
    }));

    const { useAppStore } = await import("@/state/app-store");
    const { initSpellPersistence } = await import("@/state/spell-persistence");

    initSpellPersistence();
    await vi.advanceTimersByTimeAsync(0);

    expect(useAppStore.getState().spells.map((s) => s.id)).toEqual(["saved-1"]);
    saveSpells.mockClear();

    useAppStore.getState().addSpell(spell("new-1", "New spell"));
    await vi.advanceTimersByTimeAsync(199);
    expect(saveSpells).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(1);
    expect(saveSpells).toHaveBeenCalledTimes(1);

    const savedPayload = JSON.parse(saveSpells.mock.calls[0][0] as string) as Spell[];
    expect(savedPayload.map((s) => s.id)).toEqual(["new-1", "saved-1"]);
  });

  it("saves a change made before hydration finishes", async () => {
    let finishLoad!: (value: string) => void;
    const loadSpells = vi.fn(
      () =>
        new Promise<string>((resolve) => {
          finishLoad = resolve;
        })
    );
    const saveSpells = vi.fn().mockResolvedValue(undefined);
    vi.doMock("@/lib/tauri", () => ({ loadSpells, saveSpells }));
    vi.doMock("@tauri-apps/api/window", () => ({
      getCurrentWindow: () => ({
        onCloseRequested: vi.fn().mockResolvedValue(vi.fn()),
        destroy: vi.fn().mockResolvedValue(undefined),
      }),
    }));

    const { useAppStore } = await import("@/state/app-store");
    const { initSpellPersistence } = await import("@/state/spell-persistence");

    initSpellPersistence();
    await Promise.resolve();

    useAppStore.getState().addSpell(spell("local-1", "Local spell"));
    finishLoad(JSON.stringify([spell("saved-1", "Saved spell")]));
    await vi.advanceTimersByTimeAsync(0);

    expect(saveSpells).toHaveBeenCalledTimes(1);
    const savedPayload = JSON.parse(saveSpells.mock.calls[0][0] as string) as Spell[];
    expect(savedPayload.map((s) => s.id).sort()).toEqual(["local-1", "saved-1"]);
  });
});
