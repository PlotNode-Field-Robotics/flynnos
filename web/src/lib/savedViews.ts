// Saved views, kept on this device.
//
// A saved view is a name and the address query of the Views screen (kind,
// layout, sort, filters, words, smart filter). The query is the whole state of
// the screen, so saving is writing it down and opening is putting it back.
//
// They are kept in browser storage and are not shared between devices: a
// synced store would be a new kind of record on the server, which needs a
// decision before it is built (RL-30). It holds no item data, only choices.

const KEY = 'flynn-saved-views';
const MAX = 50;

export interface SavedView {
  id: string;
  name: string;
  /** The Views address query without the leading `?`. */
  query: string;
}

function read(): SavedView[] {
  try {
    const raw: unknown = JSON.parse(localStorage.getItem(KEY) ?? '[]');
    if (!Array.isArray(raw)) return [];
    return (raw as Record<string, unknown>[])
      .filter((v) => v && typeof v.id === 'string' && typeof v.name === 'string' && typeof v.query === 'string')
      .map((v) => ({ id: v.id as string, name: v.name as string, query: v.query as string }));
  } catch {
    return [];
  }
}

export function listSaved(): SavedView[] {
  return read();
}

/** Save under a name. A name already used is replaced. Null when the name is empty or storage is off. */
export function saveView(name: string, query: string): SavedView[] | null {
  const n = name.trim().slice(0, 60);
  if (!n) return null;
  const rest = read().filter((v) => v.name.toLowerCase() !== n.toLowerCase());
  const list = [...rest, { id: `sv-${Date.now().toString(36)}-${rest.length}`, name: n, query }].slice(-MAX);
  try {
    localStorage.setItem(KEY, JSON.stringify(list));
  } catch {
    return null;
  }
  return list;
}

export function removeSaved(id: string): SavedView[] {
  const list = read().filter((v) => v.id !== id);
  try {
    localStorage.setItem(KEY, JSON.stringify(list));
  } catch {
    // storage off: the list on screen is what we could keep
  }
  return list;
}
