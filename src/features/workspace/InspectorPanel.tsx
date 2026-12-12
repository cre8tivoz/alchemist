import { useEffect, useState } from "react";
import { Database, Cpu, Check, Layers, X } from "lucide-react";
import { useAppStore } from "@/state/app-store";
import { cn } from "@/lib/utils";
import { checkProvider } from "@/lib/tauri";
import type { MemPalaceStructure, ProviderHealth } from "@/lib/tauri";

interface InspectorPanelProps {
  // Optimization (⚡ Bolt): Accept palace prop from parent Workspace component
  // to avoid making a duplicate parseMempalace IPC/disk call on mount.
  palace?: MemPalaceStructure | null;
}

export function InspectorPanel({ palace }: InspectorPanelProps) {
  const activeSource = useAppStore((s) => s.activeSource);
  const dataSourceType = useAppStore((s) => s.dataSourceType);
  const activeProvider = useAppStore((s) => s.activeProvider);
  const lastValidation = useAppStore((s) => s.lastValidation);

  // Ask the provider itself, so the status matches what will happen on send.
  const [health, setHealth] = useState<ProviderHealth | null>(null);
  const [isCheckingProvider, setIsCheckingProvider] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setIsCheckingProvider(true);

    const check = async () => {
      try {
        const result = await checkProvider(
          activeProvider.type,
          activeProvider.url,
          activeProvider.model
        );
        if (!cancelled) setHealth(result);
      } catch {
        if (!cancelled) setHealth(null);
      } finally {
        if (!cancelled) setIsCheckingProvider(false);
      }
    };

    void check();
    return () => {
      cancelled = true;
    };
  }, [activeProvider.type, activeProvider.url, activeProvider.model]);

  const isReachable = health?.reachable === true;
  const statusLabel = isCheckingProvider ? "Checking..." : isReachable ? "Running" : "Offline";

  if (!activeSource) {
    return (
      <div className="w-64 lg:w-72 h-full flex flex-col bg-[#0d0d14] border-l border-white/[0.06]">
        <Section title="DATA SOURCE">
          <p className="text-xs text-zinc-600">No database open.</p>
        </Section>
        <Section title="MODEL">
          <p className="text-xs text-zinc-600">No provider selected.</p>
        </Section>
      </div>
    );
  }

  const openedDate = activeSource.openedAt
    ? new Date(activeSource.openedAt).toLocaleString()
    : "—";

  return (
    <div className="w-64 lg:w-72 h-full flex flex-col bg-[#0d0d14] border-l border-white/[0.06] overflow-y-auto">
      {/* Database section */}
      <Section title="DATA SOURCE">
        <div className="flex items-start gap-3 mb-3">
          <div className="w-8 h-8 rounded-lg bg-violet-500/10 flex items-center justify-center shrink-0">
            <Database className="w-4 h-4 text-violet-400" />
          </div>
          <div className="min-w-0">
            <p className="text-sm font-medium text-zinc-200 truncate">
              {activeSource.fileName}
            </p>
            <p className="text-[10px] text-zinc-600 mt-0.5 uppercase tracking-wider">
              {dataSourceType === "sqlite"
                ? "SQLite Database"
                : dataSourceType === "chromadb"
                  ? "ChromaDB Palace"
                  : dataSourceType === "mempalace"
                    ? "MemPalace"
                    : "Unknown"}
            </p>
          </div>
        </div>

        <div className="space-y-2">
          <DetailRow label="Path" value={activeSource.path} mono />
          <DetailRow label="Info" value={activeSource.summary || "—"} />
          <DetailRow label="Opened" value={openedDate} />
        </div>
      </Section>

      {/* Palace structure section */}
      {dataSourceType === "mempalace" && palace && (
        <Section title="STRUCTURE">
          <div className="space-y-2">
            <div className="flex items-center gap-2">
              <Layers className="w-3.5 h-3.5 text-violet-400" />
              <span className="text-xs text-zinc-500">Wings</span>
              <span className="text-xs text-zinc-200 font-medium ml-auto">{palace.totalWings}</span>
            </div>
            <div className="flex items-center gap-2">
              <Database className="w-3.5 h-3.5 text-violet-400" />
              <span className="text-xs text-zinc-500">Rooms</span>
              <span className="text-xs text-zinc-200 font-medium ml-auto">{palace.totalRooms}</span>
            </div>
            <div className="flex items-center gap-2">
              <Cpu className="w-3.5 h-3.5 text-violet-400" />
              <span className="text-xs text-zinc-500">Drawers</span>
              <span className="text-xs text-zinc-200 font-medium ml-auto">{palace.totalDrawers}</span>
            </div>
          </div>

          {/* Per-wing breakdown */}
          <div className="mt-3 space-y-1">
            {palace.wings.map((wing) => (
              <div key={wing.name} className="flex items-center gap-2 text-xs text-zinc-500">
                <span className="w-2 h-2 rounded-full bg-violet-500/40 shrink-0" />
                <span className="truncate flex-1">{wing.name}</span>
                <span className="text-[10px] text-zinc-600">
                  {wing.rooms.length}r / {wing.rooms.reduce((s, r) => s + r.drawers.length, 0)}d
                </span>
              </div>
            ))}
          </div>
        </Section>
      )}

      {/* Model section */}
      <Section title="MODEL">
        <div className="space-y-2">
          <div className="flex items-center gap-2">
            <Cpu className="w-3.5 h-3.5 text-zinc-600" />
            <span className="text-xs text-zinc-500">Provider</span>
          </div>
          <p className="text-sm text-zinc-200 ml-5.5">
            {activeProvider.type === "ollama"
              ? "Ollama (Local)"
              : activeProvider.type === "openai"
              ? "OpenAI"
              : activeProvider.type === "deepseek"
              ? "DeepSeek"
              : activeProvider.type === "google-ai"
              ? "Google AI Studio"
              : activeProvider.type}
          </p>

          <div className="flex items-center gap-2 mt-2">
            <Cpu className="w-3.5 h-3.5 text-zinc-600" />
            <span className="text-xs text-zinc-500">Model</span>
          </div>
          <p className="text-sm text-zinc-200 ml-5.5">{activeProvider.model}</p>

          <div className="flex items-center gap-2 mt-2">
            <div className="w-3.5 h-3.5 flex items-center justify-center">
              <div
                className={cn(
                  "w-2 h-2 rounded-full",
                  isCheckingProvider
                    ? "bg-zinc-500 animate-pulse"
                    : isReachable
                      ? "bg-emerald-500 animate-pulse"
                      : "bg-red-500"
                )}
              />
            </div>
            <span className="text-xs text-zinc-500">Status</span>
            <span
              className={cn(
                "text-xs font-medium",
                isCheckingProvider
                  ? "text-zinc-400"
                  : isReachable
                    ? "text-emerald-400"
                    : "text-red-400"
              )}
            >
              {statusLabel}
            </span>
          </div>
          {!isCheckingProvider && health?.error && (
            <p className="text-[10px] text-zinc-600 ml-5.5 leading-relaxed">{health.error}</p>
          )}
        </div>
      </Section>

      {/* Safety section */}
      <Section title="SAFETY">
        {lastValidation ? (
          <div className="space-y-2">
            {lastValidation.checks.map((check) => (
              <div key={check.code} className="flex items-start gap-2.5" title={check.detail}>
                <div
                  className={cn(
                    "w-4 h-4 rounded-full flex items-center justify-center shrink-0 mt-0.5",
                    check.passed ? "bg-emerald-500/15" : "bg-red-500/15"
                  )}
                >
                  {check.passed ? (
                    <Check className="w-2.5 h-2.5 text-emerald-400" />
                  ) : (
                    <X className="w-2.5 h-2.5 text-red-400" />
                  )}
                </div>
                <span
                  className={cn(
                    "text-xs",
                    check.passed ? "text-zinc-300" : "text-red-300/80"
                  )}
                >
                  {check.label}
                </span>
              </div>
            ))}
            {lastValidation.wasAmended && lastValidation.amendmentNote && (
              <p className="text-[10px] text-amber-300/70 mt-1 leading-relaxed">
                {lastValidation.amendmentNote}
              </p>
            )}
          </div>
        ) : (
          <p className="text-xs text-zinc-600">Run a query to see its safety checks.</p>
        )}

        <p className="text-[10px] text-zinc-600 mt-3 leading-relaxed">
          All queries are read-only. Your data never leaves your machine.
        </p>
      </Section>
    </div>
  );
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="px-4 py-4 border-b border-white/[0.06] last:border-b-0">
      <h3 className="text-[11px] font-semibold text-zinc-500 uppercase tracking-widest mb-3">
        {title}
      </h3>
      {children}
    </div>
  );
}

function DetailRow({ label, value, mono }: { label: string; value: string; mono?: boolean }) {
  return (
    <div className="flex items-start gap-2">
      <span className="text-xs text-zinc-600 w-16 shrink-0">{label}</span>
      <span
        className={cn(
          "text-xs text-zinc-400 truncate",
          mono && "font-['JetBrains_Mono'] text-[11px]"
        )}
      >
        {value}
      </span>
    </div>
  );
}
