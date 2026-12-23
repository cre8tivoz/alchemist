import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ResultsTable } from "@/features/results/ResultsTable";

describe("ResultsTable", () => {
  it("renders rows, null values, and allows sorting", () => {
    render(
      <ResultsTable
        columns={["name", "age"]}
        rows={[
          ["Mira", 34],
          ["Sol", null],
        ]}
        truncated={false}
      />
    );

    expect(screen.getByText("Mira")).toBeInTheDocument();
    expect(screen.getByText("34")).toBeInTheDocument();
    expect(screen.getByText("NULL")).toBeInTheDocument();

    fireEvent.click(
      screen.getByRole("button", { name: /name, sort ascending/i })
    );
    expect(
      screen.getByRole("button", { name: /name, sort descending/i })
    ).toBeInTheDocument();
  });

  it("shows a truncation notice when more rows exist", () => {
    render(
      <ResultsTable
        columns={["name"]}
        rows={[["Mira"]]}
        truncated={true}
      />
    );

    expect(
      screen.getByText("Showing 1 row. More rows are available.")
    ).toBeInTheDocument();
  });
});
