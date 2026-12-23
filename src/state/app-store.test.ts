import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore, type QueryResultData, type RecentSource } from "@/state/app-store";
import type { ValidatedQuery } from "@/lib/tauri";

const initialState = useAppStore.getState();

function source(path: string, fileName: string): RecentSource {
  return {
    path,
    fileName,
    type: "sqlite",
    openedAt: "2026-12-23T00:00:00.000Z",
    summary: "1 table",
  };
}

const validation: ValidatedQuery = {
  originalSql: "SELECT * FROM potions",
  finalSql: "SELECT * FROM potions LIMIT 1000",
  checks: [
    {
      code: "select_only",
      label: "SELECT-only query",
      passed: true,
      detail: "Query is a SELECT or WITH statement.",
    },
  ],
  wasAmended: true,
  amendmentNote: "No LIMIT clause found. Added LIMIT 1000 automatically.",
};

const results: QueryResultData = {
  columns: ["name"],
  rows: [["Moon Tonic"]],
  rowCount: 1,
  truncated: false,
  elapsedMs: 3,
  mode: "sql",
};

beforeEach(() => {
  useAppStore.setState(initialState, true);
  localStorage.clear();
});

describe("privacy mode settings", () => {
  it("updates and persists the selected privacy mode", () => {
    for (const mode of ["minimal", "standard", "full"] as const) {
      useAppStore.getState().settings.setPrivacyMode(mode);
      expect(useAppStore.getState().settings.privacyMode).toBe(mode);
      expect(
        JSON.parse(localStorage.getItem("alchemist_settings") ?? "{}").privacyMode
      ).toBe(mode);
    }
  });

  it("marks cloud consent as acknowledged and persists it", () => {
    useAppStore.getState().settings.setCloudConsent(true);
    expect(useAppStore.getState().settings.cloudConsent).toBe(true);
    expect(useAppStore.getState().settings.cloudConsentAcknowledged).toBe(true);
    expect(
      JSON.parse(localStorage.getItem("alchemist_settings") ?? "{}")
    ).toMatchObject({
      cloudConsent: true,
      cloudConsentAcknowledged: true,
    });
  });
});

describe("source-switch race protection", () => {
  it("invalidates pending work when the active source changes", () => {
    useAppStore.getState().setActiveSource(source("/a.db", "a.db"));
    const epochAtStart = useAppStore.getState().dataEpoch;

    useAppStore.getState().setActiveSource(source("/b.db", "b.db"));

    expect(useAppStore.getState().dataEpoch).not.toBe(epochAtStart);
  });

  it("does not invalidate work when the same source is selected again", () => {
    const sourceA = source("/a.db", "a.db");
    useAppStore.getState().setActiveSource(sourceA);
    const epochAtStart = useAppStore.getState().dataEpoch;

    useAppStore.getState().setActiveSource({ ...sourceA });

    expect(useAppStore.getState().dataEpoch).toBe(epochAtStart);
  });
});

describe("validation and result state", () => {
  it("clears old SQL, results, and validation when the source changes", () => {
    useAppStore.getState().setActiveSource(source("/a.db", "a.db"));
    useAppStore.getState().setGeneratedSql("SELECT 1");
    useAppStore.getState().setLastValidation(validation);
    useAppStore.getState().setCurrentResults(results);

    useAppStore.getState().setActiveSource(source("/b.db", "b.db"));

    const state = useAppStore.getState();
    expect(state.generatedSql).toBeNull();
    expect(state.lastValidation).toBeNull();
    expect(state.currentResults).toBeNull();
  });

  it("keeps validation and results when the same source is selected again", () => {
    const sourceA = source("/a.db", "a.db");
    useAppStore.getState().setActiveSource(sourceA);
    useAppStore.getState().setGeneratedSql("SELECT 1");
    useAppStore.getState().setLastValidation(validation);
    useAppStore.getState().setCurrentResults(results);

    useAppStore.getState().setActiveSource({ ...sourceA });

    const state = useAppStore.getState();
    expect(state.generatedSql).toBe("SELECT 1");
    expect(state.lastValidation).toBe(validation);
    expect(state.currentResults).toBe(results);
  });

  it("bumps the data epoch explicitly when a spell is loaded", () => {
    const before = useAppStore.getState().dataEpoch;
    useAppStore.getState().bumpDataEpoch();
    expect(useAppStore.getState().dataEpoch).toBe(before + 1);
  });
});
