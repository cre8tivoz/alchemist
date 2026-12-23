import type { QueryResultData } from "@/state/app-store";

export type ExportFormat = "csv" | "markdown" | "json";

export function formatFileName(ext: string, now = new Date()): string {
  const ts = now.toISOString().replace(/[:.]/g, "-").slice(0, 19);
  return `alchemist-results-${ts}.${ext}`;
}

export function csvCell(v: unknown): string {
  const s = String(v ?? "");
  if (s.includes(",") || s.includes('"') || s.includes("\n") || s.includes("\r")) {
    const escaped = s.replace(/"/g, '""');
    return `"${escaped}"`;
  }
  return s;
}

export function mdCell(v: unknown): string {
  const s = String(v ?? "");
  const escaped = s.replace(/\|/g, "\\|");
  // Optimization (⚡ Bolt): Use single regex pass for newline replacements instead of 3 chained calls
  return escaped.replace(/\r\n|[\r\n]/g, "<br>");
}

function buildJsonContent(results: QueryResultData): string {
  const json = results.rows.map((row) => {
    const obj: Record<string, unknown> = {};
    results.columns.forEach((col, i) => {
      obj[col] = row[i];
    });
    return obj;
  });
  return JSON.stringify(json, null, 2);
}

function buildCsvContent(results: QueryResultData): string {
  const header = results.columns.map(csvCell).join(",");
  const rows = results.rows.map((row) => row.map(csvCell).join(","));
  return [header, ...rows].join("\n");
}

function buildMarkdownContent(results: QueryResultData): string {
  const header = `| ${results.columns.map(mdCell).join(" | ")} |`;
  const separator = `| ${results.columns.map(() => "---").join(" | ")} |`;
  const rows = results.rows.map(
    (row) => `| ${row.map(mdCell).join(" | ")} |`
  );
  return [header, separator, ...rows].join("\n");
}

export function buildExportContent(
  results: QueryResultData,
  format: ExportFormat
): string {
  if (format === "json") return buildJsonContent(results);
  if (format === "csv") return buildCsvContent(results);
  return buildMarkdownContent(results);
}
