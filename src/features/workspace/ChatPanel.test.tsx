import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatPanel } from "@/features/workspace/ChatPanel";
import { useAppStore } from "@/state/app-store";

const validateSqlMock = vi.fn();
const validateAndRunMock = vi.fn();

vi.mock("@/lib/tauri", () => ({
  validateSql: (...args: unknown[]) => validateSqlMock(...args),
  validateAndRun: (...args: unknown[]) => validateAndRunMock(...args),
  generateQuery: vi.fn(),
  getSchema: vi.fn(),
  saveFile: vi.fn(),
}));

const initialState = useAppStore.getState();

beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn();
});

beforeEach(() => {
  validateSqlMock.mockReset();
  validateAndRunMock.mockReset();
  useAppStore.setState(initialState, true);
  localStorage.clear();
});

describe("ChatPanel source-switch race protection", () => {
  it("drops a completed query when the active source changes mid-run", async () => {
    const sourceA = {
      path: "/a.db",
      fileName: "a.db",
      type: "sqlite" as const,
      openedAt: "2026-12-23T00:00:00.000Z",
      summary: "1 table",
    };
    const sourceB = { ...sourceA, path: "/b.db", fileName: "b.db" };

    useAppStore.getState().setActiveSource(sourceA);
    useAppStore.getState().setGeneratedSql("SELECT * FROM potions");

    validateSqlMock.mockResolvedValue({
      originalSql: "SELECT * FROM potions",
      finalSql: "SELECT * FROM potions LIMIT 1000",
      checks: [
        {
          code: "select_only",
          label: "SELECT-only query",
          passed: true,
          detail: "ok",
        },
        {
          code: "limit",
          label: "LIMIT clause present",
          passed: true,
          detail: "LIMIT 1000 was added automatically.",
        },
      ],
      wasAmended: true,
      amendmentNote: "No LIMIT clause found. Added LIMIT 1000 automatically.",
    });

    let finishRun!: (value: {
      columns: string[];
      rows: unknown[][];
      rowCount: number;
      truncated: boolean;
      elapsedMs: number;
    }) => void;
    validateAndRunMock.mockImplementation(
      () =>
        new Promise((resolve) => {
          finishRun = resolve;
        })
    );

    render(<ChatPanel />);

    fireEvent.click(screen.getByRole("button", { name: /run query/i }));
    const dialog = await screen.findByRole("dialog", { name: /sql preview/i });
    const runButton = within(dialog).getByRole("button", {
      name: /run query/i,
    });
    await waitFor(() => expect(runButton).not.toBeDisabled());
    fireEvent.click(runButton);

    await waitFor(() => expect(validateAndRunMock).toHaveBeenCalled());

    act(() => {
      useAppStore.getState().setActiveSource(sourceB);
    });
    await act(async () => {
      finishRun({
        columns: ["name"],
        rows: [["Moon Tonic"]],
        rowCount: 1,
        truncated: false,
        elapsedMs: 5,
      });
    });

    await waitFor(() =>
      expect(useAppStore.getState().currentResults).toBeNull()
    );
  });
});
