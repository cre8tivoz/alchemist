import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ResultsPanel } from "@/features/results/ResultsPanel";
import { useAppStore, type QueryResultData } from "@/state/app-store";

const initialState = useAppStore.getState();

const results: QueryResultData = {
  columns: ["id", "name"],
  rows: [
    [1, "Mira"],
    [2, "Sol"],
  ],
  rowCount: 2,
  truncated: true,
  elapsedMs: 5,
  mode: "sql",
};

beforeEach(() => {
  useAppStore.setState(initialState, true);
});

describe("ResultsPanel pagination", () => {
  it("shows Load more and the export scope when more rows exist", () => {
    useAppStore.getState().setCurrentResults(results);
    const onLoadMore = vi.fn();

    render(<ResultsPanel onExport={vi.fn()} onLoadMore={onLoadMore} />);

    fireEvent.click(
      screen.getByRole("button", { name: /load more rows/i })
    );
    expect(onLoadMore).toHaveBeenCalledTimes(1);
    expect(
      screen.getByText(/Exports include only the rows loaded so far/i)
    ).toBeInTheDocument();
  });

  it("hides Load more and the export scope when all rows are loaded", () => {
    useAppStore
      .getState()
      .setCurrentResults({ ...results, truncated: false });

    render(<ResultsPanel onExport={vi.fn()} onLoadMore={vi.fn()} />);

    expect(
      screen.queryByRole("button", { name: /load more rows/i })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByText(/Exports include only the rows loaded so far/i)
    ).not.toBeInTheDocument();
  });
});
