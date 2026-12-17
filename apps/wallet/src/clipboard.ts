/**
 * Read the clipboard for a Paste button.
 *
 * In the app this goes through the system's own clipboard (the official
 * clipboard plugin, read only): Android's web view refuses the web way of
 * asking, which is why the buttons used to answer "blocked". In a browser
 * (the design preview) the web call is all there is.
 *
 * Only ever call this from a tap: Android shows its own "pasted from your
 * clipboard" notice each time an app reads it.
 *
 * Returns the text, or "" when there is nothing (or nothing that is text)
 * to paste. Throws when the clipboard can't be read at all.
 */
export async function readClipboard(): Promise<string> {
  const inApp = typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
  if (!inApp) return (await navigator.clipboard.readText()) ?? "";
  const { invoke } = await import("@tauri-apps/api/core");
  try {
    return (await invoke<string>("plugin:clipboard-manager|read_text")) ?? "";
  } catch (e) {
    if (nothingToPaste(e)) return "";
    throw e;
  }
}

/** The plugin's ways of saying the clipboard holds no text (empty, or a picture). */
export function nothingToPaste(e: unknown): boolean {
  const text = (typeof e === "string" ? e : e instanceof Error ? e.message : String(e ?? "")).toLowerCase();
  return text.includes("empty") || text.includes("not implemented") || text.includes("not available in the requested format") || text.includes("contentnotavailable");
}
