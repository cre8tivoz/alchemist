import { describe, expect, it } from "vitest";
import {
  buildExportContent,
  csvCell,
  formatFileName,
  mdCell,
} from "@/features/workspace/export-format";
import type { QueryResultData } from "@/state/app-store";

const results: QueryResultData = {
  columns: ["name", "note"],
  rows: [
    ["Mira", 'a,b"c'],
    ["Sol", "line1\nline2"],
  ],
  rowCount: 2,
  truncated: false,
  elapsedMs: 4,
  mode: "sql",
};

describe("export escaping", () => {
  it("quotes CSV cells with commas, quotes, and newlines", () => {
    expect(csvCell(null)).toBe("");
    expect(csvCell(undefined)).toBe("");
    expect(csvCell(42)).toBe("42");
    expect(csvCell("plain")).toBe("plain");
    expect(csvCell("a,b")).toBe('"a,b"');
    expect(csvCell('say "hi"')).toBe('"say ""hi"""');
    expect(csvCell("line1\nline2")).toBe('"line1\nline2"');
    expect(csvCell("line1\rline2")).toBe('"line1\rline2"');
  });

  it("escapes CSV headers and cells", () => {
    expect(buildExportContent(results, "csv")).toBe(
      'name,note\nMira,"a,b""c"\nSol,"line1\nline2"'
    );
  });

  it("escapes Markdown pipes and newlines", () => {
    expect(mdCell("a|b")).toBe("a\\|b");
    expect(mdCell("a\r\nb\nc\rd")).toBe("a<br>b<br>c<br>d");
    expect(buildExportContent(results, "markdown")).toBe(
      "| name | note |\n| --- | --- |\n| Mira | a,b\"c |\n| Sol | line1<br>line2 |"
    );
  });

  it("builds JSON objects keyed by column names", () => {
    expect(JSON.parse(buildExportContent(results, "json"))).toEqual([
      { name: "Mira", note: 'a,b"c' },
      { name: "Sol", note: "line1\nline2" },
    ]);
  });

  it("uses a timestamped file name", () => {
    expect(
      formatFileName("csv", new Date("2026-01-02T03:04:05.678Z"))
    ).toBe("alchemist-results-2026-01-02T03-04-05.csv");
  });
});
