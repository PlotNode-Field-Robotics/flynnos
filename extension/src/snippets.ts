// Saved snippets are Flynn's own text, kept in chrome.storage.local (not
// secrets; never put a token or password in a snippet).

export interface Snippet {
  id: string;
  name: string;
  text: string;
}

const KEY = "flynnos.snippets";
export const MAX_SNIPPETS = 50;
export const MAX_SNIPPET_CHARS = 20_000;

export async function loadSnippets(): Promise<Snippet[]> {
  const got = await chrome.storage.local.get(KEY);
  const v = got[KEY];
  if (!Array.isArray(v)) return [];
  return v.filter(
    (s): s is Snippet =>
      typeof s === "object" && s !== null && typeof s.id === "string" && typeof s.name === "string" && typeof s.text === "string",
  );
}

export function validateSnippet(name: string, text: string): string | null {
  if (name.trim() === "") return "Give the snippet a name.";
  if (text.trim() === "") return "The snippet is empty.";
  if (text.length > MAX_SNIPPET_CHARS) return "That snippet is too long.";
  return null;
}

export async function addSnippet(name: string, text: string): Promise<void> {
  const err = validateSnippet(name, text);
  if (err) throw new Error(err);
  const all = await loadSnippets();
  if (all.length >= MAX_SNIPPETS) throw new Error("Too many snippets; delete one first.");
  all.push({ id: crypto.randomUUID(), name: name.trim(), text });
  await chrome.storage.local.set({ [KEY]: all });
}

export async function deleteSnippet(id: string): Promise<void> {
  const all = (await loadSnippets()).filter((s) => s.id !== id);
  await chrome.storage.local.set({ [KEY]: all });
}
