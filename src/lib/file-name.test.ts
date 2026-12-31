import { describe, expect, it } from "vitest";
import { fileNameFromPath } from "./file-name";

describe("fileNameFromPath", () => {
  it("handles Windows paths", () => {
    expect(fileNameFromPath("C:\\Users\\witch\\palace.yaml")).toBe("palace.yaml");
    expect(fileNameFromPath("C:\\Users\\witch\\chroma\\")).toBe("chroma");
  });

  it("handles macOS and Linux paths", () => {
    expect(fileNameFromPath("/Users/witch/palace.yaml")).toBe("palace.yaml");
  });

  it("falls back to the input when there is no name", () => {
    expect(fileNameFromPath("/")).toBe("/");
  });
});
