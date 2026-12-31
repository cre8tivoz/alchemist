import { describe, expect, it } from "vitest";
import capability from "../../src-tauri/capabilities/default.json";

describe("window permissions", () => {
  it("lets the window close while a close-requested listener is active", () => {
    // Tauri's onCloseRequested (used by spell persistence) finishes the close
    // with destroy(). Without this permission the app cannot be closed.
    expect(capability.permissions).toContain("core:window:allow-destroy");
  });
});
