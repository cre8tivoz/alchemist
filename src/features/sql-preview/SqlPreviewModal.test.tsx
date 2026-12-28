import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import { SqlPreviewModal } from "./SqlPreviewModal";
import { useAppStore } from "@/state/app-store";
import type { ValidatedQuery } from "@/lib/tauri";

const validateSqlMock = vi.fn();

vi.mock("@/lib/tauri", () => ({
  validateSql: (...args: unknown[]) => validateSqlMock(...args),
}));

const successfulValidation: ValidatedQuery = {
  originalSql: "SELECT * FROM potions;",
  finalSql: "SELECT * FROM potions;",
  checks: [
    { code: "single", label: "Single SQL statement", passed: true, detail: "" },
    { code: "readonly", label: "SELECT-only query", passed: true, detail: "" },
    { code: "keywords", label: "No dangerous keywords detected", passed: true, detail: "" },
    { code: "limit", label: "LIMIT clause present", passed: true, detail: "" },
  ],
  wasAmended: false,
  amendmentNote: null,
};

const failedValidation: ValidatedQuery = {
  originalSql: "DROP TABLE potions;",
  finalSql: "DROP TABLE potions;",
  checks: [
    { code: "single", label: "Single SQL statement", passed: true, detail: "" },
    { code: "readonly", label: "SELECT-only query", passed: false, detail: "Write operations are blocked." },
    { code: "keywords", label: "No dangerous keywords detected", passed: false, detail: "DROP is not allowed." },
    { code: "limit", label: "LIMIT clause present", passed: true, detail: "" },
  ],
  wasAmended: false,
  amendmentNote: null,
};

describe("SqlPreviewModal (#155)", () => {
  beforeEach(() => {
    validateSqlMock.mockReset();
    useAppStore.getState().setLastValidation(null);
  });

  it("shows the safety checks for the previewed query", async () => {
    validateSqlMock.mockResolvedValue(successfulValidation);
    render(
      <SqlPreviewModal sql="SELECT * FROM potions;" onClose={() => {}} onRun={() => {}} />
    );
    await waitFor(() => {
      expect(screen.getByText("SELECT-only query")).toBeTruthy();
    });
  });

  it("runs the blocked query button state for a failed check", async () => {
    validateSqlMock.mockResolvedValue(failedValidation);
    render(
      <SqlPreviewModal sql="DROP TABLE potions;" onClose={() => {}} onRun={() => {}} />
    );
    const runButton = await waitFor(() => {
      const button = screen.getByRole("button", { name: "Run Query" });
      expect(button.hasAttribute("disabled")).toBe(true);
      return button;
    });
    expect(runButton).toBeTruthy();
  });

  it("stores the validation for the previewed query, even when a check fails (#155)", async () => {
    // The Inspector reads lastValidation. Before #155 the modal never wrote
    // it, so the right panel kept the PREVIOUS query's green checks while
    // this query was blocked.
    validateSqlMock.mockResolvedValue(failedValidation);
    render(
      <SqlPreviewModal sql="DROP TABLE potions;" onClose={() => {}} onRun={() => {}} />
    );
    await waitFor(() => {
      expect(useAppStore.getState().lastValidation).not.toBeNull();
    });
    const stored = useAppStore.getState().lastValidation;
    expect(stored?.checks.some((c) => !c.passed)).toBe(true);
    expect(stored?.finalSql).toBe("DROP TABLE potions;");
  });

  it("does not store a validation once the modal has closed", async () => {
    validateSqlMock.mockImplementation(
      () => new Promise((resolve) => setTimeout(() => resolve(successfulValidation), 50))
    );
    const { unmount } = render(
      <SqlPreviewModal sql="SELECT * FROM potions;" onClose={() => {}} onRun={() => {}} />
    );
    // Close before the async validation lands.
    unmount();
    await new Promise((r) => setTimeout(r, 100));
    expect(useAppStore.getState().lastValidation).toBeNull();
  });
});
