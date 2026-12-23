// Ids are numbers too, but a chart of "potion by id" says nothing.
export function isIdLike(name: string): boolean {
  const n = name.trim().toLowerCase();
  return (
    n === "id" ||
    n === "uuid" ||
    n === "guid" ||
    n === "pk" ||
    n.endsWith("_id") ||
    n.endsWith("_key")
  );
}

export function isNumericColumn(rows: unknown[][], index: number): boolean {
  const sample = rows.slice(0, 10).map((row) => row[index]);
  return (
    sample.length > 0 &&
    sample.every(
      (v) => v !== null && v !== undefined && v !== "" && !isNaN(Number(v))
    )
  );
}

export interface ColumnDefaults {
  numericCols: number[];
  valueCol: number;
  labelCol: number;
}

export function pickDefaults(
  columns: string[],
  rows: unknown[][]
): ColumnDefaults {
  const numericCols: number[] = [];
  const textCols: number[] = [];

  columns.forEach((_col, i) => {
    if (isNumericColumn(rows, i)) numericCols.push(i);
    else textCols.push(i);
  });

  const valueCol =
    numericCols.find((i) => !isIdLike(columns[i])) ?? numericCols[0] ?? -1;

  const labelCol =
    textCols.find((i) => !isIdLike(columns[i])) ??
    numericCols.find((i) => i !== valueCol && !isIdLike(columns[i])) ??
    textCols[0] ??
    numericCols.find((i) => i !== valueCol) ??
    -1;

  return { numericCols, valueCol, labelCol };
}
