/** Last part of a file path. Accepts both "/" and the Windows "\" separator. */
export function fileNameFromPath(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() || path;
}
