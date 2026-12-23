export const CLOUD_PROVIDER_TYPES = [
  "openai",
  "deepseek",
  "google-ai",
  "custom",
] as const;

export const CLOUD_CONSENT_MESSAGE =
  "**Cloud provider consent is off.** Open Settings → Privacy & Data, review the notice, and allow cloud providers before sending schema data.";

export function isCloudProviderType(type: string): boolean {
  return (CLOUD_PROVIDER_TYPES as readonly string[]).includes(type);
}

export function needsCloudConsent(
  providerType: string,
  cloudConsent: boolean
): boolean {
  return isCloudProviderType(providerType) && !cloudConsent;
}
