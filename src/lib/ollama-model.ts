/**
 * Choose which installed Ollama model to use. Keep the saved model when it is
 * installed. Otherwise take the first one that can answer questions: embedding
 * models are listed too, but Ollama rejects prompts sent to them.
 */
export function pickOllamaModel(installed: string[], saved?: string): string | undefined {
  if (saved) {
    const match = installed.find((name) => name === saved || name === `${saved}:latest`);
    if (match) return match;
  }
  return installed.find((name) => !/embed|(^|\/)(bge|all-minilm)/i.test(name));
}
