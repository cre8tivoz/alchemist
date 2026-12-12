import { useEffect, useMemo, useState } from "react";
import {
  BarChart,
  Bar,
  XAxis,
  YAxis,
  CartesianGrid,
  PieChart,
  Pie,
  LineChart,
  Line,
  Legend,
} from "recharts";
import {
  ChartContainer,
  ChartTooltip,
  ChartTooltipContent,
} from "@/components/ui/chart";
import { BarChart3, PieChart as PieChartIcon, TrendingUp } from "lucide-react";
import { cn } from "@/lib/utils";

interface ResultsChartsProps {
  columns: string[];
  rows: unknown[][];
}

type ChartType = "bar" | "line" | "pie";

const CHART_COLORS = [
  "var(--chart-1)",
  "var(--chart-2)",
  "var(--chart-3)",
  "var(--chart-4)",
  "var(--chart-5)",
  "#C084FC",
  "#34D399",
  "#FBBF24",
  "#F472B6",
  "#60A5FA",
];

// Ids are numbers too, but a chart of "potion by id" says nothing.
function isIdLike(name: string): boolean {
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

function isNumericColumn(rows: unknown[][], index: number): boolean {
  const sample = rows.slice(0, 10).map((row) => row[index]);
  return (
    sample.length > 0 &&
    sample.every(
      (v) => v !== null && v !== undefined && v !== "" && !isNaN(Number(v))
    )
  );
}

interface ColumnDefaults {
  numericCols: number[];
  valueCol: number;
  labelCol: number;
}

function pickDefaults(columns: string[], rows: unknown[][]): ColumnDefaults {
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

const chartTypeIcons: Record<ChartType, React.ReactNode> = {
  bar: <BarChart3 className="w-3.5 h-3.5" />,
  line: <TrendingUp className="w-3.5 h-3.5" />,
  pie: <PieChartIcon className="w-3.5 h-3.5" />,
};

export function ResultsCharts({ columns, rows }: ResultsChartsProps) {
  const defaults = useMemo(() => pickDefaults(columns, rows), [columns, rows]);

  const [chartType, setChartType] = useState<ChartType>("bar");
  const [labelCol, setLabelCol] = useState(defaults.labelCol);
  const [valueCol, setValueCol] = useState(defaults.valueCol);

  // New results mean new columns: start again from the detected defaults.
  useEffect(() => {
    setChartType("bar");
    setLabelCol(defaults.labelCol);
    setValueCol(defaults.valueCol);
  }, [defaults.labelCol, defaults.valueCol]);

  const chartData = useMemo(
    () =>
      rows.map((row) => ({
        label: String(row[labelCol] ?? ""),
        value: Number(row[valueCol] ?? 0),
      })),
    [rows, labelCol, valueCol]
  );

  // Slice colours live in the data, so the legend can match them. Cell is
  // deprecated in Recharts 3, and the pie shape does not feed the legend.
  const pieData = useMemo(
    () =>
      chartData.map((entry, i) => ({
        ...entry,
        fill: CHART_COLORS[i % CHART_COLORS.length],
      })),
    [chartData]
  );

  if (defaults.valueCol === -1 || defaults.labelCol === -1) {
    return (
      <div className="flex flex-col items-center justify-center py-12 text-zinc-600">
        <BarChart3 className="w-8 h-8 mb-2 opacity-50" />
        <p className="text-sm">No chart could be built from this data.</p>
        <p className="text-xs text-zinc-700 mt-1">
          Charts need at least one numeric column and one other column to label it.
        </p>
      </div>
    );
  }

  const chartConfig = {
    value: {
      label: columns[valueCol],
      color: CHART_COLORS[0],
    },
    label: {
      label: columns[labelCol],
    },
  };

  const selectClass =
    "h-8 rounded-lg bg-white/[0.04] border border-white/[0.08] text-xs text-zinc-300 px-2 focus:outline-none focus:border-violet-500/40";

  return (
    <div className="rounded-xl border border-border bg-background p-6">
      {/* Controls */}
      <div className="flex flex-wrap items-center gap-2 mb-5">
        <div className="flex items-center gap-1 rounded-lg border border-white/[0.08] p-0.5">
          {(["bar", "line", "pie"] as ChartType[]).map((type) => (
            <button
              key={type}
              type="button"
              aria-label={`Show a ${type} chart`}
              aria-pressed={chartType === type}
              title={`${type} chart`}
              onClick={() => setChartType(type)}
              className={cn(
                "flex items-center gap-1.5 h-7 px-2.5 rounded-md text-[11px] capitalize transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-violet-500",
                chartType === type
                  ? "bg-violet-600/20 text-violet-300"
                  : "text-zinc-500 hover:text-zinc-300 hover:bg-white/[0.04]"
              )}
            >
              {chartTypeIcons[type]}
              {type}
            </button>
          ))}
        </div>

        <label className="flex items-center gap-1.5 text-[11px] text-zinc-500">
          Label
          <select
            aria-label="Label column"
            value={labelCol}
            onChange={(e) => setLabelCol(Number(e.target.value))}
            className={selectClass}
          >
            {columns.map((col, i) => (
              <option key={`label-${col}-${i}`} value={i}>
                {col}
              </option>
            ))}
          </select>
        </label>

        <label className="flex items-center gap-1.5 text-[11px] text-zinc-500">
          Value
          <select
            aria-label="Value column"
            value={valueCol}
            onChange={(e) => setValueCol(Number(e.target.value))}
            className={selectClass}
          >
            {defaults.numericCols.map((i) => (
              <option key={`value-${columns[i]}-${i}`} value={i}>
                {columns[i]}
              </option>
            ))}
          </select>
        </label>
      </div>

      <div className="h-[320px]">
        {chartType === "bar" && (
          <ChartContainer config={chartConfig}>
            <BarChart data={chartData} margin={{ bottom: 24, left: 8 }}>
              <CartesianGrid strokeDasharray="3 3" stroke="var(--secondary)" />
              <XAxis
                dataKey="label"
                tick={{ fontSize: 11, fill: "var(--muted-foreground)" }}
                axisLine={{ stroke: "var(--border)" }}
                tickLine={false}
                label={{
                  value: columns[labelCol],
                  position: "insideBottom",
                  offset: -12,
                  fontSize: 11,
                  fill: "var(--muted-foreground)",
                }}
              />
              <YAxis
                tick={{ fontSize: 11, fill: "var(--muted-foreground)" }}
                axisLine={false}
                tickLine={false}
                label={{
                  value: columns[valueCol],
                  angle: -90,
                  position: "insideLeft",
                  fontSize: 11,
                  fill: "var(--muted-foreground)",
                }}
              />
              <ChartTooltip
                cursor={{ fill: "rgba(138,74,251,0.08)" }}
                content={<ChartTooltipContent />}
              />
              <Legend wrapperStyle={{ fontSize: 11 }} />
              <Bar
                dataKey="value"
                name={columns[valueCol]}
                fill="var(--chart-1)"
                radius={[4, 4, 0, 0]}
                maxBarSize={48}
              />
            </BarChart>
          </ChartContainer>
        )}

        {chartType === "line" && (
          <ChartContainer config={chartConfig}>
            <LineChart data={chartData} margin={{ bottom: 24, left: 8 }}>
              <CartesianGrid strokeDasharray="3 3" stroke="var(--secondary)" />
              <XAxis
                dataKey="label"
                tick={{ fontSize: 11, fill: "var(--muted-foreground)" }}
                axisLine={{ stroke: "var(--border)" }}
                tickLine={false}
                label={{
                  value: columns[labelCol],
                  position: "insideBottom",
                  offset: -12,
                  fontSize: 11,
                  fill: "var(--muted-foreground)",
                }}
              />
              <YAxis
                tick={{ fontSize: 11, fill: "var(--muted-foreground)" }}
                axisLine={false}
                tickLine={false}
                label={{
                  value: columns[valueCol],
                  angle: -90,
                  position: "insideLeft",
                  fontSize: 11,
                  fill: "var(--muted-foreground)",
                }}
              />
              <ChartTooltip
                cursor={{ stroke: "rgba(138,74,251,0.3)" }}
                content={<ChartTooltipContent />}
              />
              <Legend wrapperStyle={{ fontSize: 11 }} />
              <Line
                type="monotone"
                dataKey="value"
                name={columns[valueCol]}
                stroke="var(--chart-1)"
                strokeWidth={2}
                dot={{ fill: "var(--chart-1)", r: 3 }}
                activeDot={{ r: 5, fill: "var(--chart-1)" }}
              />
            </LineChart>
          </ChartContainer>
        )}

        {chartType === "pie" && (
          <ChartContainer config={chartConfig}>
            <PieChart>
              <Pie
                data={pieData}
                dataKey="value"
                nameKey="label"
                cx="50%"
                cy="50%"
                outerRadius={90}
                innerRadius={45}
                // Many slices leave no room for gaps.
                paddingAngle={chartData.length <= 12 ? 2 : 0}
              />
              <ChartTooltip content={<ChartTooltipContent />} />
              <Legend wrapperStyle={{ fontSize: 11 }} />
            </PieChart>
          </ChartContainer>
        )}
      </div>

      <p className="text-[11px] text-zinc-600 mt-3">
        Showing {columns[valueCol]} by {columns[labelCol]}.
      </p>
    </div>
  );
}
