import { useEffect, useState } from "react";
import { X, Check, AlertTriangle, Loader2, Shield } from "lucide-react";
import { Button } from "@/components/ui/button";
import { SqlBlock } from "@/features/workspace/SqlBlock";
import { cn } from "@/lib/utils";
import { validateSql } from "@/lib/tauri";
import type { ValidatedQuery } from "@/lib/tauri";
import { useDialogDismiss } from "@/lib/use-dialog-dismiss";
import { useAppStore } from "@/state/app-store";

interface SqlPreviewModalProps {
  sql: string;
  onClose: () => void;
  onRun: () => void;
}

export function SqlPreviewModal({ sql, onClose, onRun }: SqlPreviewModalProps) {
  const dialogRef = useDialogDismiss<HTMLDivElement>(onClose);
  const [validation, setValidation] = useState<ValidatedQuery | null>(null);
  const [isChecking, setIsChecking] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setIsChecking(true);
    setError(null);
    setValidation(null);

    const check = async () => {
      // Capture the epoch before the await: if the source changed while the
      // validation was in flight, the result is stale and must not land.
      const epochAtStart = useAppStore.getState().dataEpoch;
      try {
        const result = await validateSql(sql);
        if (!cancelled) {
          setValidation(result);
          // The Inspector must show the checks for THIS query — including a
          // failed one — not the previous query's green checks (issue #155).
          // This stores the result even when a check fails, so the right
          // panel never reads "safe" for a query that cannot run.
          if (useAppStore.getState().dataEpoch === epochAtStart) {
            useAppStore.getState().setLastValidation(result);
          }
        }
      } catch (e) {
        if (!cancelled) {
          setError(typeof e === "string" ? e : e instanceof Error ? e.message : String(e));
        }
      } finally {
        if (!cancelled) setIsChecking(false);
      }
    };

    void check();
    return () => {
      cancelled = true;
    };
  }, [sql]);

  const checks = validation?.checks ?? [];
  const hasFailedCheck = checks.some((check) => !check.passed);
  const canRun = !isChecking && !error && !hasFailedCheck;
  // The backend appends a LIMIT when the query has none. Show the SQL that
  // will really run, not the SQL that came from the model.
  const sqlToRun = validation?.finalSql ?? sql;

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-label="SQL preview"
        className="w-full max-w-2xl max-h-full flex flex-col rounded-2xl border border-white/[0.1] bg-[#0d0d14] shadow-2xl shadow-black/50 overflow-hidden"
      >
        {/* Header */}
        <div className="flex items-center justify-between px-5 py-4 border-b border-white/[0.06] shrink-0">
          <h2 className="text-sm font-semibold text-zinc-100">SQL Preview</h2>
          <button
            type="button"
            aria-label="Close modal"
            title="Close"
            onClick={onClose}
            className="w-7 h-7 rounded-lg flex items-center justify-center hover:bg-white/[0.08] transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-violet-500"
          >
            <X className="w-4 h-4 text-zinc-500" />
          </button>
        </div>

        {/* Body */}
        <div className="p-5 space-y-5 overflow-y-auto min-h-0 flex-1">
          {/* SQL block */}
          <SqlBlock sql={sqlToRun} className="border-violet-500/15" />

          {/* Amendment note */}
          {validation?.wasAmended && (
            <div className="flex items-start gap-2.5 px-3 py-2 rounded-lg bg-amber-500/5 border border-amber-500/15">
              <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0 mt-0.5" />
              <p className="text-xs text-amber-200/80 leading-relaxed">
                {validation.amendmentNote ?? "The query was changed before it runs."} The SQL above
                includes that change.
              </p>
            </div>
          )}

          {/* Safety checks */}
          <div>
            <h3 className="text-xs font-semibold text-zinc-500 uppercase tracking-widest mb-3 flex items-center gap-2">
              <Shield className="w-3.5 h-3.5" />
              SAFETY CHECKS
            </h3>

            {isChecking && (
              <div className="flex items-center gap-2 px-3 py-2 text-sm text-zinc-400">
                <Loader2 className="w-4 h-4 animate-spin" />
                Checking the query...
              </div>
            )}

            {!isChecking && error && (
              <div className="flex items-start gap-3 px-3 py-2 rounded-lg bg-red-500/5">
                <AlertTriangle className="w-4 h-4 text-red-400 shrink-0 mt-0.5" />
                <span className="text-sm text-red-300/80">{error}</span>
              </div>
            )}

            {!isChecking && !error && (
              <div className="grid grid-cols-1 gap-2">
                {checks.map((check) => (
                  <div
                    key={check.code}
                    className={cn(
                      "flex items-start gap-3 px-3 py-2 rounded-lg",
                      check.passed ? "bg-emerald-500/5" : "bg-red-500/5"
                    )}
                  >
                    <div
                      className={cn(
                        "w-5 h-5 rounded-full flex items-center justify-center shrink-0",
                        check.passed ? "bg-emerald-500/15" : "bg-red-500/15"
                      )}
                    >
                      {check.passed ? (
                        <Check className="w-3 h-3 text-emerald-400" />
                      ) : (
                        <X className="w-3 h-3 text-red-400" />
                      )}
                    </div>
                    <div className="min-w-0">
                      <p className="text-sm text-zinc-300">{check.label}</p>
                      {check.detail && (
                        <p className="text-xs text-zinc-500 mt-0.5 leading-relaxed">{check.detail}</p>
                      )}
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>

          {/* Safety message */}
          <p className="text-xs text-zinc-500 leading-relaxed">
            This query will not modify your database. Results are capped so the app stays
            responsive.
          </p>
        </div>

        {/* Footer */}
        <div className="flex items-center justify-between gap-2.5 px-5 py-4 border-t border-white/[0.06] bg-white/[0.02] shrink-0">
          <p className="text-xs text-zinc-600">
            {!isChecking && !error && hasFailedCheck ? "Fix the failed checks to run this query." : ""}
          </p>
          <div className="flex items-center gap-2.5">
            <Button
              variant="ghost"
              onClick={onClose}
              className="h-9 px-4 rounded-lg text-xs font-medium text-zinc-400 hover:text-zinc-200 hover:bg-white/[0.06]"
            >
              Cancel
            </Button>
            <Button
              onClick={onRun}
              disabled={!canRun}
              className="h-9 px-5 rounded-lg text-xs font-medium bg-violet-600 hover:bg-violet-500 text-white disabled:bg-zinc-800 disabled:text-zinc-600"
            >
              Run Query
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
