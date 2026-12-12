import { Sidebar } from "@/components/layout/Sidebar";
import { ErrorBoundary } from "@/components/ErrorBoundary";
import { VaultScreen } from "@/features/vault/VaultScreen";
import { Workspace } from "@/features/workspace/Workspace";
import { SpellsScreen } from "@/features/spells/SpellsScreen";
import { SettingsScreen } from "@/features/settings/SettingsScreen";
import { useAppStore } from "@/state/app-store";
import { useKeyboardShortcuts } from "@/hooks/useKeyboardShortcuts";
import { AlchemistIcon } from "@/components/icons/AlchemistIcon";
import { IS_MAC, shortcut } from "@/lib/platform";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Minus, Square, X } from "lucide-react";

// The window has no native decorations, so these buttons are the only way to
// close, minimise or maximise it with the mouse.
async function windowAction(action: "close" | "minimize" | "maximize") {
  if (!("__TAURI_INTERNALS__" in window)) return;
  const win = getCurrentWindow();
  if (action === "close") await win.close();
  else if (action === "minimize") await win.minimize();
  else await win.toggleMaximize();
}

// macOS shows round dots on the left, in the system order.
const macWindowButtons = [
  { action: "close", label: "Close window", color: "bg-[#FF5F57]" },
  { action: "minimize", label: "Minimize window", color: "bg-[#FEBC2E]" },
  { action: "maximize", label: "Maximize window", color: "bg-[#28C840]" },
] as const;

// Windows and Linux show square buttons on the right.
const systemWindowButtons = [
  {
    action: "minimize",
    label: "Minimize window",
    Icon: Minus,
    color: "hover:bg-white/10 hover:text-zinc-100",
  },
  {
    action: "maximize",
    label: "Maximize window",
    Icon: Square,
    color: "hover:bg-white/10 hover:text-zinc-100",
  },
  {
    action: "close",
    label: "Close window",
    Icon: X,
    color: "hover:bg-[#E81123] hover:text-white",
  },
] as const;

export function AppShell() {
  const activeView = useAppStore((s) => s.activeView);

  useKeyboardShortcuts();

  const shortcutHint = () => {
    const hints: string[] = [];
    if (activeView !== "vault")
      hints.push(shortcut("⌘O Open Vault", "Ctrl+O Open Vault"));
    if (activeView === "workspace") {
      hints.push(shortcut("⌘↵ Run Query", "Ctrl+Enter Run Query"));
      hints.push(shortcut("⌘S Save Spell", "Ctrl+S Save Spell"));
    }
    return hints;
  };

  const renderView = () => {
    switch (activeView) {
      case "vault":
        return <ErrorBoundary name="Vaults"><VaultScreen /></ErrorBoundary>;
      case "workspace":
        return <ErrorBoundary name="Workspace"><Workspace /></ErrorBoundary>;
      case "spells":
        return <ErrorBoundary name="Spells"><SpellsScreen /></ErrorBoundary>;
      case "settings":
        return <ErrorBoundary name="Settings"><SettingsScreen /></ErrorBoundary>;
      default:
        return <ErrorBoundary name="Vaults"><VaultScreen /></ErrorBoundary>;
    }
  };

  return (
    <div className="h-screen w-screen overflow-hidden bg-black flex items-center justify-center p-3 select-none">
      {/* Window frame */}
      <div className="h-full w-full max-w-[1400px] rounded-2xl border border-white/[0.08] overflow-hidden flex flex-col bg-[#0a0a0f] shadow-2xl shadow-black/60">
        {/* Title bar */}
        <div
          data-tauri-drag-region
          className="h-9 flex items-center gap-2 px-4 bg-[#0d0d14] border-b border-white/[0.06] shrink-0"
        >
          {IS_MAC && (
            <div className="flex gap-1.5">
              {macWindowButtons.map((btn) => (
                <button
                  key={btn.action}
                  type="button"
                  aria-label={btn.label}
                  title={btn.label}
                  onClick={() => windowAction(btn.action)}
                  className={`w-3 h-3 rounded-full hover:brightness-125 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white/50 ${btn.color}`}
                />
              ))}
            </div>
          )}
          <AlchemistIcon
            size={16}
            className={`text-violet-500 pointer-events-none ${IS_MAC ? "ml-3" : ""}`}
          />
          <span
            data-tauri-drag-region
            className="text-xs text-zinc-600 ml-1.5 font-medium"
          >
            Alchemist
          </span>
          <div data-tauri-drag-region className="flex-1 self-stretch" />
          <div className="flex items-center gap-2">
            {shortcutHint().map((hint) => (
              <kbd
                key={hint}
                className="hidden sm:inline-flex items-center gap-1 px-1.5 py-0.5 text-[9px] font-medium text-zinc-600 bg-white/[0.04] rounded border border-white/[0.06]"
              >
                {hint}
              </kbd>
            ))}
          </div>
          {!IS_MAC && (
            <div className="flex items-stretch self-stretch -mr-4 ml-1">
              {systemWindowButtons.map((btn) => (
                <button
                  key={btn.action}
                  type="button"
                  aria-label={btn.label}
                  title={btn.label}
                  onClick={() => windowAction(btn.action)}
                  className={`w-11 flex items-center justify-center text-zinc-500 transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-white/40 ${btn.color}`}
                >
                  <btn.Icon size={12} strokeWidth={1.75} />
                </button>
              ))}
            </div>
          )}
        </div>

        {/* Body */}
        <div className="flex flex-1 overflow-hidden">
          <Sidebar />
          {renderView()}
        </div>
      </div>
    </div>
  );
}
