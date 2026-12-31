import { describe, expect, it } from "vitest";
import { pickOllamaModel } from "./ollama-model";

describe("pickOllamaModel", () => {
  const installed = ["nomic-embed-text:latest", "llama3.2:latest", "gemma4:e4b"];

  it("keeps the saved model when it is installed", () => {
    expect(pickOllamaModel(installed, "gemma4:e4b")).toBe("gemma4:e4b");
    expect(pickOllamaModel(installed, "llama3.2")).toBe("llama3.2:latest");
  });

  it("skips embedding models when the saved one is missing", () => {
    expect(pickOllamaModel(installed, "missing:7b")).toBe("llama3.2:latest");
    expect(pickOllamaModel(installed)).toBe("llama3.2:latest");
  });

  it("returns nothing when only embedding models are installed", () => {
    expect(pickOllamaModel(["nomic-embed-text:latest", "bge-m3:latest"])).toBeUndefined();
  });
});
