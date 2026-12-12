import { useEffect, useRef } from "react";

const FOCUSABLE =
  'a[href], button:not([disabled]), textarea:not([disabled]), input:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])';

/**
 * Shared keyboard behaviour for the app's dialogs: Escape closes, Tab stays
 * inside the dialog, focus starts inside it, and focus returns on close.
 * Attach the returned ref to the dialog panel, and call onClose from the
 * backdrop so a click outside also closes it.
 */
export function useDialogDismiss<T extends HTMLElement>(
  onClose: () => void,
  isOpen = true
) {
  const ref = useRef<T>(null);
  const closeRef = useRef(onClose);

  useEffect(() => {
    closeRef.current = onClose;
  }, [onClose]);

  useEffect(() => {
    // The dialog panel only exists while it is open, so wait for that render.
    if (!isOpen) return;

    const node = ref.current;
    if (!node) return;

    const previous = document.activeElement as HTMLElement | null;

    const firstOnOpen = node.querySelector<HTMLElement>(FOCUSABLE);
    firstOnOpen?.focus();

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        closeRef.current();
        return;
      }

      if (event.key !== "Tab") return;

      const items = Array.from(node.querySelectorAll<HTMLElement>(FOCUSABLE)).filter(
        (item) => item.offsetParent !== null
      );

      if (items.length === 0) {
        event.preventDefault();
        return;
      }

      const first = items[0];
      const last = items[items.length - 1];
      const active = document.activeElement;

      if (event.shiftKey && (active === first || !node.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && (active === last || !node.contains(active))) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", handleKeyDown);

    return () => {
      document.removeEventListener("keydown", handleKeyDown);
      previous?.focus?.();
    };
  }, [isOpen]);

  return ref;
}
