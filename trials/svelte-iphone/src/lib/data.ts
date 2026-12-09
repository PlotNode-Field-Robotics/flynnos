// Synthetic data only. Deterministic, so the smoke tour can rely on it.

export type Ticket = {
  id: string;
  title: string;
  status: "backlog" | "doing" | "review" | "done";
  priority: "low" | "normal" | "high";
  owner: string;
};

const VERBS = ["Replace", "Inspect", "Calibrate", "Label", "Document", "Test", "Reorder", "Clean", "Move", "Review"];
const THINGS = ["pump", "valve", "sensor", "panel", "filter", "relay", "gate", "meter", "fan", "cable"];
const PLACES = ["shed", "garage", "loft", "cellar", "yard", "bay 3", "rack B", "bench 2", "tower", "hall"];
const STATUSES: Ticket["status"][] = ["backlog", "doing", "review", "done"];
const PRIORITIES: Ticket["priority"][] = ["low", "normal", "high"];

function lcg(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    return s / 0x100000000;
  };
}

export function makeTickets(count: number): Ticket[] {
  const rand = lcg(42);
  const pick = <T>(xs: readonly T[]): T => xs[Math.floor(rand() * xs.length)] as T;
  const out: Ticket[] = [];
  for (let i = 1; i <= count; i++) {
    out.push({
      id: `T-${String(i).padStart(4, "0")}`,
      title: `${pick(VERBS)} ${pick(THINGS)} in ${pick(PLACES)}`,
      status: pick(STATUSES),
      priority: pick(PRIORITIES),
      owner: `unit-${String(1 + Math.floor(rand() * 12)).padStart(2, "0")}`,
    });
  }
  return out;
}

export const TICKETS: readonly Ticket[] = makeTickets(5000);

export type ColId = "todo" | "doing" | "done";
export type Card = { id: string; title: string };

export const COLUMN_TITLES: Record<ColId, string> = { todo: "To do", doing: "Doing", done: "Done" };
export const COLUMN_IDS: readonly ColId[] = ["todo", "doing", "done"];

export function initialBoard(): Record<ColId, Card[]> {
  return {
    todo: [1, 2, 3, 4].map((n) => ({ id: `c${n}`, title: `Card ${n}` })),
    doing: [5, 6].map((n) => ({ id: `c${n}`, title: `Card ${n}` })),
    done: [7].map((n) => ({ id: `c${n}`, title: `Card ${n}` })),
  };
}
