import { describe, expect, it } from "vitest";
import {
  CLOUD_PROVIDER_TYPES,
  isCloudProviderType,
  needsCloudConsent,
} from "@/lib/provider-consent";

describe("cloud provider consent", () => {
  it("treats only cloud provider types as cloud providers", () => {
    for (const type of CLOUD_PROVIDER_TYPES) {
      expect(isCloudProviderType(type)).toBe(true);
    }
    expect(isCloudProviderType("ollama")).toBe(false);
    expect(isCloudProviderType("unknown")).toBe(false);
  });

  it("requires consent for cloud providers when consent is off", () => {
    expect(needsCloudConsent("openai", false)).toBe(true);
    expect(needsCloudConsent("deepseek", false)).toBe(true);
    expect(needsCloudConsent("google-ai", false)).toBe(true);
    expect(needsCloudConsent("custom", false)).toBe(true);
  });

  it("allows cloud providers after consent and local providers always", () => {
    expect(needsCloudConsent("openai", true)).toBe(false);
    expect(needsCloudConsent("ollama", false)).toBe(false);
    expect(needsCloudConsent("mempalace", false)).toBe(false);
  });
});
