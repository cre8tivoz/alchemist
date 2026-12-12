// Shortcut labels follow the system: macOS shows the Command key, other
// systems show Ctrl.

function detectMac(): boolean {
  if (typeof navigator === "undefined") return false;
  const ua = `${navigator.platform ?? ""} ${navigator.userAgent ?? ""}`;
  return /Mac|iPhone|iPad/.test(ua);
}

export const IS_MAC = detectMac();

/** "⌘O" on macOS, "Ctrl+O" on Windows and Linux. */
export function shortcut(mac: string, other: string): string {
  return IS_MAC ? mac : other;
}
