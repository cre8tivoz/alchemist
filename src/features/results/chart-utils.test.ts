import { describe, expect, it } from "vitest";
import {
  isIdLike,
  isNumericColumn,
  pickDefaults,
} from "@/features/results/chart-utils";

describe("chart selection", () => {
  it("detects id-like column names", () => {
    expect(isIdLike("id")).toBe(true);
    expect(isIdLike("User_ID")).toBe(true);
    expect(isIdLike("external_key")).toBe(true);
    expect(isIdLike("pk")).toBe(true);
    expect(isIdLike("uuid")).toBe(true);
    expect(isIdLike("identity")).toBe(false);
    expect(isIdLike("valid")).toBe(false);
  });

  it("detects numeric columns from sample rows", () => {
    const rows = [
      [1, "Mira"],
      [2, "Sol"],
    ];
    expect(isNumericColumn(rows, 0)).toBe(true);
    expect(isNumericColumn(rows, 1)).toBe(false);
    expect(isNumericColumn([], 0)).toBe(false);
    expect(isNumericColumn([[null], [""], [undefined]], 0)).toBe(false);
  });

  it("skips id columns for the value axis", () => {
    const columns = ["id", "name", "amount"];
    const rows = [
      [1, "Mira", 10],
      [2, "Sol", 20],
    ];
    expect(pickDefaults(columns, rows)).toEqual({
      numericCols: [0, 2],
      valueCol: 2,
      labelCol: 1,
    });
  });

  it("falls back when a column has no chartable data", () => {
    expect(pickDefaults(["name", "city"], [["Mira", "Melbourne"]])).toEqual({
      numericCols: [],
      valueCol: -1,
      labelCol: 0,
    });
    expect(pickDefaults(["id", "name"], [[1, "Mira"]])).toEqual({
      numericCols: [0],
      valueCol: 0,
      labelCol: 1,
    });
  });
});
