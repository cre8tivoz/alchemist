import { useEffect, useState } from "react";
import { AlertTriangle, ArrowRight, ExternalLink } from "lucide-react";
import { Button } from "@/components/ui/button";
import { checkApiKey, checkProvider } from "@/lib/tauri";
import type { ProviderHealth } from "@/lib/tauri";
import { useAppStore } from "@/state/app-store";

const PROVIDER_LABELS: Record<string, string> = {
  ollama: "Ollama",
  openai: "OpenAI",
  deepseek: "DeepSeek",
  "google-ai": "Google AI Studio",
  custom: "your provider",
};

/**
 * Shown above the chat input when the provider cannot be reached. It says
 * whether the local model is not running or a cloud key is missing, and gives
 * the next step instead of one generic "Not configured" message.
 */
export function ProviderSetupHint() {
  const activeProvider = useAppStore((s) => s.activeProvider);
  const setActiveView = useAppStore((s) => s.setActiveView);

  const [health, setHealth] = useState<ProviderHealth | null>(null);
  const [hasKey, setHasKey] = useState<boolean | null>(null);
  const [checked, setChecked] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setChecked(false);

    const run = async () => {
      try {
        const result = await checkProvider(
          activeProvider.type,
          activeProvider.url,
          activeProvider.model
        );
        if (!cancelled) setHealth(result);

        // A cloud failure says little on its own, so ask whether a key is saved.
        let keyStored: boolean | null = null;
        if (activeProvider.type !== "ollama") {
          try {
            keyStored = await checkApiKey(`${activeProvider.type}_api_key`);
          } catch {
            keyStored = null;
          }
        }
        if (!cancelled) setHasKey(keyStored);
      } catch {
        if (!cancelled) setHealth(null);
      } finally {
        if (!cancelled) setChecked(true);
      }
    };

    void run();
    return () => {
      cancelled = true;
    };
  }, [activeProvider.type, activeProvider.url, activeProvider.model]);

  if (!checked) return null;

  const isLocal = activeProvider.type === "ollama";
  const label = PROVIDER_LABELS[activeProvider.type] ?? "your provider";
  const errorText = health?.error ?? "";

  // Ollama answers health checks even with no model pulled.
  const needsModel = isLocal && health?.reachable === true && health.modelCount === 0;

  if (health?.reachable && !needsModel) return null;

  const noKey = hasKey === false;

  return (
    <div className="mb-3 rounded-xl border border-amber-500/20 bg-amber-500/5 px-4 py-3">
      <div className="flex items-start gap-2.5">
        <AlertTriangle className="w-4 h-4 text-amber-400 shrink-0 mt-0.5" />
        <div className="min-w-0 flex-1">
          <p className="text-xs text-amber-200/90 font-medium">
            {needsModel
              ? "Ollama is running, but it has no model yet."
              : isLocal
                ? "Ollama is not running."
                : noKey
                  ? `No API key saved for ${label}.`
                  : `${label} could not be reached.`}
          </p>

          {isLocal ? (
            <ol className="mt-2 space-y-1 text-[11px] text-zinc-400 leading-relaxed list-decimal list-inside">
              <li>
                Install Ollama from{" "}
                <a
                  href="https://ollama.com"
                  target="_blank"
                  rel="noreferrer"
                  className="text-violet-300 hover:text-violet-200 underline underline-offset-2"
                >
                  ollama.com
                  <ExternalLink className="w-2.5 h-2.5 inline ml-1 -mt-0.5" />
                </a>
              </li>
              <li>
                Start it with{" "}
                <code className="px-1 py-0.5 rounded bg-white/[0.06] text-zinc-300 font-mono">
                  ollama serve
                </code>
              </li>
              <li>
                Get a model with{" "}
                <code className="px-1 py-0.5 rounded bg-white/[0.06] text-zinc-300 font-mono">
                  ollama pull llama3.2
                </code>
              </li>
            </ol>
          ) : (
            <p className="mt-1.5 text-[11px] text-zinc-400 leading-relaxed">
              Add a key for {label} in Settings. A local Ollama model also works
              and needs no key.
            </p>
          )}

          {errorText && (
            <p className="mt-2 text-[10px] text-zinc-600 leading-relaxed break-words">
              {errorText}
            </p>
          )}

          <div className="mt-2.5 flex items-center gap-2">
            <Button
              onClick={() => setActiveView("settings")}
              className="h-7 px-2.5 rounded-lg text-[11px] font-medium bg-white/[0.06] hover:bg-white/[0.1] text-zinc-200"
            >
              Open Settings
              <ArrowRight className="w-3 h-3 ml-1" />
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
