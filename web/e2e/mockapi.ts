import type { Page, Route } from '@playwright/test';

// A mocked /api/v1/auth for the e2e tests. The real routes (and their crypto)
// are tested in Rust; this stand-in checks what the browser sends (shape,
// order, the WebAuthn client data) and answers with the same JSON shapes
// (crates/flynnos-portal-api, auth_routes.rs). All data here is synthetic.

export const LINK = 'fos_el_synthetic_link_0001';
export const RP_ID = 'localhost';

/** Synthetic attached files for the item page (hash to the bytes and headers the mock sends). */
export const PNG_HASH = '1'.repeat(64);
export const ZIP_HASH = '2'.repeat(64);
const BLOBS: Record<string, { type: string; disposition: string; body: string }> = {
  [PNG_HASH]: { type: 'image/png', disposition: 'inline; filename="wiring diagram.png"', body: 'synthetic png bytes' },
  [ZIP_HASH]: { type: 'application/octet-stream', disposition: 'attachment; filename="parts list.zip"', body: 'synthetic zip bytes' },
};
export const HASH_PHOTO = 'a'.repeat(64);
export const HASH_PDF = 'b'.repeat(64);
export const HASH_ZIP = 'c'.repeat(64);

const b64 = (s: string) => btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
const fromB64 = (s: string) => atob(s.replace(/-/g, '+').replace(/_/g, '/'));

export interface MockState {
  signedIn: boolean;
  /** Set by reauth/finish, used up by the next add or revoke (as the server does). */
  fresh: boolean;
  passkeys: { id: string; label: string; alg: string; created: number; last_used: number | null; backup_eligible: boolean }[];
  sessions: { id: string; passkey_label: string; created: number; last_seen: number; source: string; current: boolean }[];
  tokens: { id: string; agent: string; client_id: string; label: string; scopes: string[]; created: number; last_used: number; approved_by: string }[];
  /** Every call the page made, in order: "POST /auth/signin/begin". */
  calls: string[];
  /** Every request URL (with query) and body the page sent anywhere. */
  urls: string[];
  bodies: string[];
  /** The challenge each begin handed out, by challenge id. */
  challenges: Map<string, string>;
  seq: number;
  /**
   * How signin/begin answers. `discoverable`: an empty allowCredentials and
   * residentKey required (the hardened server). Otherwise the full list in
   * `allowIds` and residentKey preferred (the server on main today). The page
   * must work with both.
   */
  discoverable: boolean;
  allowIds: string[];
  /** The allowCredentials of the last sign-in or re-check begin. */
  lastAllow: string[] | null;
  /** The body and status GET /tiles answers with. */
  tiles: unknown;
  tilesStatus: number;
  /** The body and status GET /registry answers with (synthetic kinds and views). */
  registry: unknown;
  registryStatus: number;
  /** The body and status GET /github answers with. */
  github: unknown;
  githubStatus: number;
  /** The help pages GET /gem lists and GET /gem/<kind>/<name> reads (synthetic). */
  gem: { kind: string; slug: string; id: string; summary: string; stub: boolean; body: string; part_of?: string; sections?: { page: string; title: string }[] }[];
  gemSearchFails: boolean;
  /** What /api/v1/home answers (synthetic data). */
  home: HomeMock;
  /** What GET /work answers: the body, or `fail` for a 500 (synthetic data). */
  work: { fail: boolean; body: Record<string, unknown> };
  /** The body and status GET /loops answers with (synthetic checkpoints and loops). */
  loops: unknown;
  loopsStatus: number;
  /** The body and status GET /devices answers with (synthetic devices). */
  devices: unknown;
  devicesStatus: number;
  /** The item index the mock serves (synthetic rows; `seq` is the ledger position of the last change). */
  epoch: string;
  head: number;
  items: MockItem[];
  /** What GET /items/{id} answers, by id (synthetic); an id not here is a 404. */
  detail: Record<string, unknown>;
  /** What GET /items/{id}?at=N answers, by `id@N` (a Codex article's old version, C6); absent: 404. */
  detailAt?: Record<string, unknown>;
  /** Answer every /items call with a 500. */
  itemFail: boolean;
  /** "Read this for me" requests that reached the mock: item, blob and key, in order. */
  readMeLog: { id: string; blob: string | undefined; key: string }[];
  /** Answer a read-me request with this status (and an error code) instead of marking. */
  readMeRefuse: { status: number; error: string } | null;
  /** Files that reached POST /upload, by hash: served only while attached to an item. */
  uploads: Map<string, { name: string; text: string; key: string }>;
  /** Names the upload route refuses, and how. Taken off the list as they are used. */
  uploadRefuse: { name: string; status: number; error: string }[];
  /** Captures received: idempotency key to the id given. */
  captured: Map<string, string>;
  /** Hand-offs received (idempotency key, item, note), in order. */
  handoffs: { key: string; about: string; note: string }[];
  /** How POST /handoff answers: normally, a 422 refusal, or no answer at all (a dropped connection). */
  handoffMode: 'ok' | 'refused' | 'drop';
  /** Every capture request that reached the mock, in order (even replays and refusals). */
  captureLog: { subject: string; key: string; as?: string }[];
  /** Subjects the mock refuses with a 422 (nothing is filed). */
  captureRefuse: string[];
  /** Subjects the mock answers 409 idempotency_key_reused (nothing was written). */
  captureConflict: string[];
  /** Rows per /index page; 0 means all in one page. */
  pageSize: number;
  /** An /index request waits for this before it answers (it still answers as signed in if it arrived signed in). */
  indexGate: Promise<void> | null;
  /** Like indexGate, but only for pages after the first (a request with `after`). */
  laterPageGate: Promise<void> | null;
  /**
   * SSE frames the next /events answer carries (then it ends and the browser
   * reconnects). Taken off the list as they are sent. Empty: the plain
   * synthetic stream.
   */
  events: string[];
  /** A `retry:` line (ms) on every /events answer, so a test need not wait out the browser default. */
  eventsRetryMs: number | null;
  /** The smart filters the server lists, and the rows each one answers with (synthetic). */
  smart: { filters: { id: string; label: string }[]; runs: Record<string, MockItem[]>; truncated: Record<string, boolean> };
  /** Answer every /smart call with this status (0 = normal). */
  smartFail: number;
  /** Every body POSTed to /command, in order, parsed. */
  commands: Record<string, unknown>[];
  /** Plans the mock made, by id: the ops it will apply. */
  plans: Map<string, Record<string, unknown>[]>;
  /** Receipts the mock gave, by id: what each update replaced (for undo). */
  receipts: Map<string, { id: string; field: string; was: unknown }[]>;
  /** Refuse the next plan with this status and error code (null = accept). */
  planRefuse: { status: number; error: string; problems?: string[] } | null;
  /** The ticket categories GET /categories answers (synthetic); null: an older server without the route. */
  categories: CategoryMock[] | null;
  /** Owner plans waiting for a passkey answer, by plan id, and the ops applied that way. */
  ownerPlans: Map<string, Record<string, unknown>>;
  ownerApplied: Record<string, unknown>[];
  /** Stored files POST /owner/file knows, by hex hash (FT-1554). */
  storedFiles: Record<string, StoredFileMock>;
  /** What GET /owner/files answers; null: it fails. Absent: no such files. */
  loose?: { files: { blob: string; names: string[]; name_hidden: boolean; older?: string[]; never_used: boolean; from: { item: string; removed_at: number | null } | null; mime: string; size: number; uploaded: { at: number; by: string } }[]; total: number; never: number; hidden: number } | null;
  /** Hashes a set's plan already finds in use. */
  blockedAtPlan?: string[];
  /** Hashes that come into use after a set is planned, before the passkey. */
  comesIntoUse?: string[];
  /** The next forget is done, but the server could not delete everything. */
  purgeIncomplete?: boolean;
  /** Writes whose answer is lost once, though the write is done: an op name. Taken out as it is used. */
  /** The home time zone the security list names; absent, the device's zone is used. */
  timeZone?: string;
  /** Flynn's marks on GEM pages (FT-716): the server's list, and how it misbehaves (synthetic). */
  marks: MockMarks;
  loseAnswer: Set<string>;
  /** What a lost answer looks like: the connection drops (null), or a gateway's error status. */
  loseAnswerAs: number | null;
  /** The physical OK page (Portal stage 11): one synthetic waiting approval. */
  approvals: ApprovalMock;
  /** Notes (FT-863): what GET /notes and /notes/<id> answer (synthetic). */
  notes: Record<string, unknown>[];
}

export interface CategoryMock {
  id: string;
  v: string;
  code: string;
  label: string;
  archived?: boolean;
  open: number;
}

/** A few synthetic categories: two areas (one with subs), one hidden sub, one hidden area with a sub. */
export const CATEGORIES = (): CategoryMock[] => [
  { id: 'CAT-1', v: 'v:1', code: 'home', label: 'Home', open: 2 },
  { id: 'CAT-2', v: 'v:1', code: 'home.garden', label: 'Garden', open: 3 },
  { id: 'CAT-3', v: 'v:1', code: 'home.roof', label: 'Roof', open: 0 },
  { id: 'CAT-4', v: 'v:2', code: 'home.attic', label: 'Attic', archived: true, open: 1 },
  { id: 'CAT-5', v: 'v:1', code: 'shop', label: 'Workshop', open: 0 },
  { id: 'CAT-6', v: 'v:2', code: 'boats', label: 'Boats', archived: true, open: 0 },
  { id: 'CAT-7', v: 'v:2', code: 'boats.sails', label: 'Sails', archived: true, open: 0 },
];

/** Run a category op on the mock's list, as the tickets plugin does; its refusal, or '' when done. `dry` changes nothing. */
function categoryOp(state: MockState, op: Record<string, unknown>, dry: boolean): string {
  const list = state.categories ?? [];
  if (op.op === 'update') {
    const c = list.find((x) => x.id === op.id)!;
    if (!dry) {
      c.label = String((op.set as Record<string, unknown>).label);
      c.v = `v:${Number(c.v.slice(2)) + 1}`;
    }
    return '';
  }
  const code = String(op.code);
  const had = list.find((x) => x.code === code);
  if (op.op === 'add_category') {
    if (had) return `category ${code} already exists`;
    if (!dry) list.push({ id: `CAT-${list.length + 1}`, v: 'v:1', code, label: String(op.label), open: 0 });
    return '';
  }
  if (!had) return `no category ${code}`;
  const hide = op.op === 'archive_category';
  if (!dry) for (const c of list) if (c === had || (hide && c.code.startsWith(`${code}.`))) c.archived = hide;
  return '';
}
const isCategoryOp = (op: Record<string, unknown>) => /^(add|archive|unarchive)_category$/.test(String(op.op)) || /^CAT-/.test(String(op.id));

export interface ApprovalMock {
  /** The record GET /approvals lists and open answers with (null: nothing waits). */
  record: ApprovalRecordMock | null;
  /** This session is the approval device (false: the Mac). */
  thisDevice: boolean;
  /** The credential ids open names in allowCredentials (the session's own passkey). */
  allow: string[];
  /** The two challenges the last open handed out. */
  challenge: { approve: string; deny: string } | null;
  /** Every decision that reached the mock, with whether its client data was right. */
  decided: { which: string; ok: boolean; why: string }[];
}

export interface ApprovalRecordMock {
  id: string;
  summary: string;
  agent: string;
  model: string;
  class: string;
  plan_short: string;
  ops: { device: string; action: string; setting: string | null; from: unknown; to: unknown; args: Record<string, unknown>; why: string }[];
  case: {
    equipment: string;
    setting: string;
    old_value: string;
    new_value: string;
    why: string;
    hazards: string;
    rollback: string;
    citations: string[];
  };
  state: string;
  created_ms: number;
  opened_ms: number | null;
  expires_ms: number;
}

export const APPROVAL_ID = '0a0b0c0d.0e0f1011.12131415.16171819';

/**
 * A synthetic waiting approval whose plan sets the limit to 20 while the
 * agent's summary and case say 30: the page must show 20 as what will run.
 */
export function approvalRecord(): ApprovalRecordMock {
  return {
    id: APPROVAL_ID,
    summary: 'Set Inverter A charge current from 40 A to 30 A',
    agent: 'code',
    model: 'test-model-1',
    class: 'power_equipment',
    plan_short: '1234abcd5678',
    ops: [
      {
        device: 'inverter-a',
        action: 'set',
        setting: 'charge_current_limit',
        from: 40,
        to: 20,
        args: { from: 40, setting: 'charge_current_limit', to: 20 },
        why: 'battery runs warm',
      },
    ],
    case: {
      equipment: 'Inverter A',
      setting: 'battery charge current limit',
      old_value: '40 A',
      new_value: '30 A',
      why: 'The synthetic battery bank runs warm in the afternoon.',
      hazards: 'Slower charging on cloudy days.',
      rollback: 'Set it back to 40 A.',
      citations: ['Synthetic manual p. 12'],
    },
    state: 'pending',
    created_ms: 1_760_000_000_000,
    opened_ms: null,
    expires_ms: 1_760_003_600_000,
  };
}

export interface MockItem {
  id: string;
  kind: string;
  title: string;
  status?: string;
  tags: string[];
  updated: number;
  v: string;
  seq: number;
  gone?: boolean;
  /** Tickets: category, priority and the parent's id (all synthetic). */
  category?: string;
  priority?: string;
  parent?: string;
  /** The Tickets list's own fields (FT-654), when a test gives them: labels, the lane and needs-you. */
  category_label?: string;
  area_label?: string;
  lane?: string;
  needs_you?: boolean;
  /** Who made it (FT-2010). */
  created_by?: string;
  /** The due, start and planned days (`2026-12-13`), for the list and the Tickets timeline (FT-668, FT-674). */
  due?: string;
  start?: string;
  planned?: string;
  /** What blocks it (FT-691), when a test gives it; else worked out from its page's own links, as the server does. */
  blocked_by?: string[];
  other_blockers?: number;
}

export interface HomeMock {
  /** Answer every Home call with a 500. */
  fail: boolean;
  /** Home calls wait for this before they answer (to look at the load screen). */
  gate?: Promise<void>;
  /** The digest a call with no look-back gets. */
  digest: Record<string, unknown>;
  /** The digest a call with ?hours= gets. */
  lookBack: Record<string, unknown>;
  health: Record<string, unknown>;
  /** The head of every caught-up call, in order. */
  caughtUp: number[];
}

const NEEDS = { total: 1, rows: [{ id: 'FT-900', kind: 'question', title: 'Synthetic question for the owner' }] };
const LOOPS = { total: 1, rows: [{ id: 'OL-5', text: 'Synthetic open loop' }] };

function newHome(): HomeMock {
  return {
    fail: false,
    digest: {
      mode: 'mark',
      head: 40,
      since: 30,
      since_ms: 1_760_000_000_000,
      changed_total: 4,
      hidden_groups: 0,
      finished: [],
      rolled: { readings: 0, checkpoints: 0 },
      groups: [
        {
          name: 'synthetic.alpha',
          total: 3,
          lines: [
            { outcome: 'shipped', count: 2, items: [{ id: 'FT-11', title: 'Synthetic shipped thing' }, { id: 'FT-12', title: 'Another shipped thing' }] },
            { outcome: 'stuck', count: 1, items: [{ id: 'FT-13', title: 'Synthetic stuck thing' }] },
          ],
        },
        { name: 'synthetic.beta', total: 1, lines: [{ outcome: 'opened', count: 1, items: [{ id: 'FT-14', title: null }] }] },
      ],
      needs_flynn: NEEDS,
      open_loops: LOOPS,
    },
    lookBack: {
      mode: 'hours',
      head: 40,
      since: 2,
      since_ms: 1_759_900_000_000,
      changed_total: 7,
      hidden_groups: 0,
      finished: [],
      rolled: { readings: 0, checkpoints: 0 },
      groups: [
        { name: 'synthetic.alpha', total: 7, lines: [{ outcome: 'updated', count: 7, items: [{ id: 'FT-1', title: 'Synthetic older thing' }] }] },
      ],
      needs_flynn: NEEDS,
      open_loops: LOOPS,
    },
    health: {
      at_ms: 1_760_000_100_000,
      arcade: {
        state: 'up',
        why: [],
        source: 'linux',
        age_s: 4,
        cpu_pct: 12.4,
        memory_pct: 40.2,
        disk_pct: 51,
        temp_c: null,
        uptime_s: 99_000,
        failed_units: 0,
        clock_synced: true,
        updates_pending: null,
        backup_ms: null,
      },
      portal: { server: 'flynnosd synthetic', web: null, ledger_head: 40 },
      devices: {
        worst: 'down',
        checked: 2,
        off: 0,
        targets: [
          { id: 'dev-a', name: 'Synthetic router', state: 'down', word: 'Down', important: true, why: 'does not answer', checked_s_ago: 20 },
          { id: 'dev-b', name: 'Synthetic panel', state: 'up', word: 'Up', important: false, seen_s_ago: 5 },
        ],
      },
    },
    caughtUp: [],
  };
}

const T0 = 1_760_000_000_000;

function newWork(): Record<string, unknown> {
  const at = Date.now() - 20_000;
  const row = (id: string, title: string, extra: Record<string, unknown> = {}) => ({
    id,
    kind: 'task',
    title,
    status: 'todo',
    updated_ms: at - 3 * 3_600_000,
    project: null,
    ...extra,
  });
  const proj = { id: 'PJ-1', name: 'Synthetic rover' };
  return {
    at_ms: at,
    head: 50,
    working: [
      {
        claim: 'cl-7',
        agent: 'synthetic-agent',
        session: 'syn-s1',
        expires_ms: at + 20 * 60_000,
        expires_in_s: 1200,
        items: [row('FT-31', 'Synthetic wiring job', { status: 'doing', project: proj })],
      },
    ],
    waiting_on_flynn: { total: 1, rows: [row('FT-40', 'Synthetic question for Flynn', { kind: 'question' })] },
    blocked: {
      total: 1,
      rows: [
        row('FT-32', 'Synthetic blocked thing', {
          blocked_by: [row('FT-31', 'Synthetic wiring job')],
          other_blockers: 1,
        }),
      ],
    },
    next: { total: 3, rows: [row('FT-33', 'Synthetic next thing', { project: proj, urgency: 4.5 })] },
    overdue: { total: 1, rows: [row('FT-34', 'Synthetic late thing', { due: '2026-01-02' })] },
    due_soon: { total: 0, rows: [] },
    projects: [
      {
        id: 'PJ-1',
        name: 'Synthetic rover',
        status: 'active',
        progress: 0.25,
        counts: { working: 1, waiting_on_flynn: 0, blocked: 0, next: 1, overdue: 0, due_soon: 0 },
      },
    ],
  };
}

/** What GET /devices answers: one up (with a Codex page), one off, one looked at long ago, one not looked at yet, a screen, and one waiting for Flynn's yes (synthetic). */
export function newDevices(): Record<string, unknown> {
  const now = Date.now();
  const base = { v: 'v:2', host_key_fingerprints: ['SHA256:SyntheticBenchPrintAAAAAAAAAAAAAAAAAAAAAAAAA'], port: 22, tags: [], addresses: [] as string[], jobs: [] as unknown[], up: null, checked_ms: null, last_used_ms: null, reach: 'ssh', screen_pin: '', ha_entity: '' };
  return {
    at_ms: now,
    reach: true,
    devices: [
      {
        ...base,
        id: 'DV-1',
        state: 'ready',
        name: 'bench',
        job: 'Test bench for the pump board',
        system: 'Synthetic Linux 12',
        login: 'claude',
        addresses: ['bench.example', '192.0.2.10'],
        notes: 'On the shelf by the window.\n\n- Power from the **left** socket\n- Do not unplug the <b>fan</b>',
        up: true,
        checked_ms: now - 60_000,
        last_used_ms: now - 3_600_000,
        codex: [{ id: 'CDX-1', title: 'Bench: device page' }],
        jobs: [
          { job: 'J-2', by: 'desk-a', at_ms: now - 3_600_000, why: 'Check the disk', state: 'done', ok: true, summary: 'finished', command: 'df -h' },
          { job: 'J-1', by: 'desk-b', at_ms: now - 86_400_000, why: 'Look at the log', state: 'done', ok: false, summary: 'ended with code 2', command: 'cat /var/log/missing\ncurl -H "Authorization: [masked]" x' },
        ],
      },
      {
        ...base,
        id: 'DV-2',
        state: 'ready',
        name: 'tablet',
        job: 'Wall tablet in the hall',
        system: 'Synthetic Android',
        login: 'claude',
        port: 8022,
        addresses: ['192.0.2.20'],
        notes: '',
        up: false,
        checked_ms: now - 90_000,
      },
      { ...base, id: 'DV-5', state: 'ready', name: 'old-look', job: 'Looked at long ago', system: 'Synthetic Linux', login: 'claude', addresses: ['192.0.2.50'], notes: '', checked_ms: now - 3_600_000 },
      { ...base, id: 'DV-3', state: 'ready', name: 'shed-pi', job: 'Shed sensors', system: 'Synthetic Linux', login: 'claude', addresses: ['192.0.2.40'], notes: '' },
      { ...base, id: 'DV-6', state: 'ready', name: 'hall-tv', job: 'TV screen', system: 'Synthetic TV app', login: 'claude', addresses: ['192.0.2.60'], notes: '', host_key_fingerprints: [], reach: 'screen', screen_pin: 'cd'.repeat(32), ha_entity: 'media_player.synthetic_hall' },
      {
        id: 'DV-4',
        state: 'waiting',
        v: 'v:1',
        asked_ms: now - 600_000,
        says_about_itself: { name: 'newbie', job: 'Test <b>rig</b>', system: 'Synthetic Linux', addresses: ['192.0.2.30'], login: 'claude', port: 22, tags: [], host_key_fingerprints: ['SHA256:SyntheticNewPrintBBBBBBBBBBBBBBBBBBBBBBBBBBBB'], reach: 'ssh', screen_pin: '', ha_entity: '', notes: 'Plugged in today.' },
      },
    ],
  };
}

/** What GET /loops answers: two projects, one of them with no checkpoint, and a no-project bucket. */
export interface MockMark {
  id: string;
  v: string;
  target: string;
  style: string;
  quote: string | null;
  before: string | null;
  after: string | null;
  section: string | null;
  note: string | null;
  created_ms: number;
  updated_ms: number;
}

export interface MockMarks {
  /** False: GET /marks answers 404, as a server from before marks. */
  on: boolean;
  list: MockMark[];
  n: number;
  /** The answers kept by idempotency key. */
  keys: Map<string, Record<string, unknown>>;
  plans: Map<string, Record<string, unknown>[]>;
  /** Every request fails with no answer (offline). */
  down: boolean;
  /** The next writes are done, but their answers never arrive. */
  lose: number;
  /** Writes that reached the server, in order: the op and its fields. */
  writes: Record<string, unknown>[];
  /** A write about marked words with one of these quotes fails with a server error (500), every time. */
  fail: string[];
  /** How many writes were refused with a 500 so far. */
  failed: number;
  /** How many write requests reached the server (a repeat of one key counts too). */
  sent: number;
  /** Every request is answered with this status (503: a server that is restarting); 0: no. */
  status: number;
  /** The next applies of a plan find the plan expired (410), as a server that forgot it. */
  expire: number;
}

export function newMarks(over: Partial<MockMarks> = {}): MockMarks {
  return { on: true, list: [], n: 0, keys: new Map(), plans: new Map(), down: false, lose: 0, writes: [], fail: [], failed: 0, sent: 0, status: 0, expire: 0, ...over };
}

/** A mark the server already holds. */
export function markRow(state: MockState, fields: Partial<MockMark> & { target: string; style: string }): MockMark {
  const m = state.marks;
  m.n += 1;
  const row: MockMark = { id: `MK-${m.n}`, v: 'v:1', quote: null, before: null, after: null, section: null, note: null, created_ms: 1_800_000_000_000 + m.n, updated_ms: 1_800_000_000_000 + m.n, ...fields };
  m.list.push(row);
  return row;
}

export function newLoops(): Record<string, unknown> {
  const DAY = 86_400_000;
  return {
    now_ms: T0,
    head: 40,
    loops_total: 3,
    projects_total: 2,
    projects: [
      {
        id: 'PJ-1',
        name: 'Synthetic shed',
        status: 'active',
        checkpoint: {
          id: 'CP-2',
          summary: 'Walls are up, roof next',
          done: ['Walls framed'],
          decided: ['F-9'],
          next: ['Order roofing'],
          blocked: ['Waiting on timber'],
          by: 'desk-a',
          by_kind: 'written',
          at_ms: T0 - 3 * 3_600_000,
          count: 2,
        },
        loops: {
          total: 2,
          more: false,
          rows: [
            { id: 'OL-3', text: 'Check the permit', owes: 'owner', item: 'SP-1', opened_ms: T0 - 4 * DAY, age_ms: 4 * DAY },
            { id: 'OL-7', text: 'Call the supplier', owes: 'agent:desk-b', item: null, opened_ms: T0 - 90_000, age_ms: 90_000 },
          ],
        },
      },
      { id: 'PJ-2', name: 'Synthetic fence', status: null, checkpoint: null, loops: { total: 0, more: false, rows: [] } },
    ],
    no_project: {
      checkpoint: null,
      loops: {
        total: 1,
        more: false,
        rows: [{ id: 'OL-4', text: '<b>not bold</b> water the plants', owes: null, item: null, opened_ms: T0 - 2 * DAY, age_ms: 2 * DAY }],
      },
    },
  };
}

/** The registry the server sends (same shape as crates/flynnosd/src/portal_registry.rs), synthetic kinds. */
export function newRegistry() {
  const columns = [
    { name: 'id', label: 'ID', type: 'text', sort: true, filter: false },
    { name: 'title', label: 'Title', type: 'text', sort: true, filter: false },
    { name: 'kind', label: 'Kind', type: 'text', sort: true, filter: false },
    { name: 'status', label: 'Status', type: 'select', sort: true, filter: true },
    { name: 'tags', label: 'Tags', type: 'tags', sort: false, filter: true },
    { name: 'updated', label: 'Updated', type: 'date', sort: true, filter: false },
  ];
  const table = {
    id: 'table',
    label: 'Table',
    layout: 'table',
    columns: ['id', 'title', 'status', 'tags', 'updated'],
    sort: { column: 'updated', dir: 'desc' },
    filters: ['status', 'tags'],
  };
  const list = {
    id: 'list',
    label: 'List',
    layout: 'list',
    columns: ['title', 'status', 'updated'],
    sort: { column: 'updated', dir: 'desc' },
    filters: ['status', 'tags'],
  };
  // a layout this page cannot draw (no map layout is built): it must be skipped, not break the page
  const map = { ...list, id: 'map', label: 'Map', layout: 'map' };
  return {
    version: 'synthetic/1',
    item_path: '/i/{id}',
    layouts: ['list', 'table'],
    columns,
    kinds: [
      {
        name: 'task',
        prefix: 'FT',
        label: 'Tasks',
        singular: 'task',
        accent: 'live',
        default_view: 'table',
        views: [table, list, map],
        fields: [
          { name: 'subject', type: 'text', required: true },
          { name: 'status', type: 'select', required: false, options: ['open', 'doing', 'done'] },
        ],
      },
      {
        name: 'article',
        prefix: 'CDX',
        label: 'Codex articles',
        singular: 'article',
        accent: 'plain',
        default_view: 'list',
        views: [list],
        fields: [{ name: 'title', type: 'text', required: true }],
      },
      {
        name: 'epic',
        prefix: 'FT',
        label: 'Epics',
        singular: 'epic',
        accent: 'live',
        default_view: 'table',
        views: [table],
        fields: [],
      },
    ],
  };
}

export interface StoredFileMock {
  size: number;
  mime: string;
  names: string[];
  uploaded: { at: number; by: string };
  name_note?: string;
  uses: string[];
  places: { item: string; kind: string; live: boolean; link?: string; field?: string; comment?: string }[];
  hidden: number;
  blockers: string[];
  text_stays_in_history: boolean;
  forgotten?: { at: number };
}

export function newState(over: Partial<MockState> = {}): MockState {
  return {
    signedIn: false,
    fresh: false,
    passkeys: [
      { id: 'pk-1', label: 'Synthetic phone', alg: 'ES256', created: T0, last_used: T0 + 60_000, backup_eligible: true },
      { id: 'pk-2', label: 'Synthetic laptop', alg: 'ES256', created: T0 + 1000, last_used: null, backup_eligible: false },
    ],
    sessions: [
      { id: 'se-1', passkey_label: 'Synthetic phone', created: T0, last_seen: T0 + 5000, source: 'phone', current: true },
      { id: 'se-2', passkey_label: 'Spare slate', created: T0, last_seen: T0 + 9000, source: 'laptop', current: false },
    ],
    tokens: [
      { id: 'gr-1', agent: 'claude', client_id: 'cli-1', label: 'Synthetic agent', scopes: ['read'], created: T0, last_used: T0 + 2000, approved_by: 'owner' },
    ],
    calls: [],
    urls: [],
    bodies: [],
    challenges: new Map(),
    seq: 0,
    discoverable: true,
    allowIds: [],
    lastAllow: null,
    // nothing set up: the server's answer when [ha_read] lists no entity
    tiles: {
      configured: false,
      source: 'home_assistant',
      provenance: 'outside',
      link: 'off',
      now_ms: T0,
      heard_ms: null,
      tiles: [],
    },
    tilesStatus: 200,
    registry: newRegistry(),
    registryStatus: 200,
    // nothing set up: the server's answer when no PERISCOPE state is named
    github: { configured: false, reported: false, stale: false, now_ms: T0, repos: [], errors: [] },
    githubStatus: 200,
    gem: [
      { kind: 'cli', slug: 'demo-run', id: 'demo run', summary: 'Runs the synthetic demo', stub: false, body: '# demo run\n\nRuns the **synthetic** demo with `--fast`.\n\n<script>window.__pwned = 1</script>\n\n- one\n- two\n' },
      { kind: 'mcp-tool', slug: 'sample', id: 'sample', summary: 'A sample tool page', stub: false, body: '# sample\n\nA sample tool.\n' },
      { kind: 'web-screen', slug: 'demo-screen', id: 'demo-screen', summary: 'A synthetic screen', stub: false, body: '# demo-screen\n\nA screen. See [the thing](../item-kind/demo_thing.md).\n' },
      {
        kind: 'item-kind',
        slug: 'demo_thing',
        id: 'demo_thing',
        summary: 'A synthetic record',
        stub: false,
        body: `# demo_thing\n\nA record.\n\n## Fields\n\n${'Some words.\n\n'.repeat(40)}## Statuses\n\n### ready\n\nIt is ready.\n\n### gone\n\nIt is gone.\n\n${'More words.\n\n'.repeat(20)}Keep the **brass** lantern [here](../web-screen/demo-screen.md).\n\n${'More words.\n\n'.repeat(60)}`,
        sections: [
          { page: 'status/demo_thing.ready', title: 'ready' },
          { page: 'status/demo_thing.gone', title: 'gone' },
        ],
      },
      { kind: 'status', slug: 'demo_thing.ready', id: 'demo_thing.ready', summary: 'It is ready.', stub: false, part_of: 'item-kind/demo_thing', body: '### ready\n\nIt is ready.\n' },
      { kind: 'status', slug: 'demo_thing.gone', id: 'demo_thing.gone', summary: 'It is gone.', stub: false, part_of: 'item-kind/demo_thing', body: '### gone\n\nIt is gone.\n' },
      { kind: 'item-kind', slug: 'demo_blank', id: 'demo_blank', summary: 'item kind `demo_blank`', stub: true, body: '# demo_blank\n\nTODO: write\n' },
    ],
    gemSearchFails: false,
    home: newHome(),
    work: { fail: false, body: newWork() },
    loops: newLoops(),
    loopsStatus: 200,
    devices: newDevices(),
    devicesStatus: 200,
    epoch: 'e1',
    head: 10,
    items: [
      { id: 'FT-1', kind: 'task', title: 'Change the synthetic generator oil', status: 'open', tags: ['generator', 'maintenance'], updated: T0, v: 'v:2', seq: 3 },
      { id: 'FT-2', kind: 'task', title: 'Replace the synthetic porch light', status: 'doing', tags: ['house'], updated: T0 + 86_400_000, v: 'v:1', seq: 4 },
      { id: 'CDX-1', kind: 'article', title: 'Synthetic generator manual notes', tags: ['generator'], updated: T0 + 2 * 86_400_000, v: 'v:1', seq: 5 },
    ],
    detail: {
      'FT-1': {
        id: 'FT-1',
        kind: 'task',
        v: 'v:2',
        title: 'Change the synthetic generator oil',
        created: T0,
        updated: T0 + 3_600_000,
        closed: null,
        provenance: { by: 'desk-a', prov: 'agent' },
        fields: [
          { name: 'title', type: 'text', value: 'Change the synthetic generator oil', prov: 'flynn' },
          { name: 'status', type: 'enum', value: 'open', prov: 'flynn' },
          // markup-looking text must show as text, never run
          { name: 'body', type: 'text', value: 'Use <b>synthetic</b> oil <img src=x onerror="window.__pwned=1">', prov: 'flynn' },
          { name: 'tags', type: 'list', value: ['generator', 'maintenance'], prov: 'flynn' },
          { name: 'steps', type: 'checklist', value: [{ text: 'drain', done: true }, { text: 'refill', done: false }], prov: 'flynn' },
        ],
        parent: { id: 'FT-9', kind: 'epic', title: 'Synthetic upkeep' },
        children: [{ id: 'FT-3', kind: 'task', title: 'Buy synthetic filter' }],
        attachments: [],
        links: [
          { link: 'LK-1', ty: 'blocks', dir: 'out', says: 'blocks', removable: true, id: 'FT-2', kind: 'task', title: 'Replace the synthetic porch light' },
          { link: 'LK-2', ty: 'references', dir: 'out', says: 'references', removable: true, ref: 'url:https://example.test/manual', external: true },
        ],
        // one file the browser shows (an image) and one it only saves (an archive)
        attachments: [
          { link: 'LK-10', hash: PNG_HASH, filename: 'wiring diagram.png', caption: 'Synthetic caption', size: 19, mime: 'image/png', inline: true },
          { link: 'LK-11', hash: ZIP_HASH, filename: 'parts list.zip', caption: null, size: 2048, mime: 'application/zip', inline: false },
        ],
        history: [
          { seq: 9, t: T0 + 3_600_000, by: 'flynn', prov: 'flynn', what: 'changed', fields: ['status'], why: [] },
          { seq: 5, t: T0, by: 'desk-a', prov: 'agent', what: 'created', fields: [], why: ['Found in the synthetic manual'] },
          { seq: 4, t: T0 - 1000, by: 'conn:synthetic', prov: 'outside', what: 'tagged', fields: ['tags'], why: [] },
        ],
      },
      'FT-2': {
        id: 'FT-2',
        kind: 'task',
        v: 'v:1',
        title: 'Replace the synthetic porch light',
        created: T0,
        updated: T0,
        closed: null,
        provenance: { by: 'flynn', prov: 'flynn' },
        fields: [{ name: 'title', type: 'text', value: 'Replace the synthetic porch light', prov: 'flynn' }],
        parent: null,
        children: [],
        links: [],
        attachments: [],
        history: [],
      },
      // a field the server could not attribute (no label): drawn as unknown, never as Flynn's
      'FT-8': {
        id: 'FT-8',
        kind: 'task',
        v: 'v:1',
        title: 'Synthetic unattributed field',
        created: T0,
        updated: T0,
        closed: null,
        provenance: { by: 'flynn', prov: 'flynn' },
        fields: [
          { name: 'title', type: 'text', value: 'Synthetic unattributed field', prov: 'flynn' },
          { name: 'description', type: 'text', value: 'Nobody can say who wrote this', prov: null },
          { name: 'status', type: 'enum', value: 'todo' },
        ],
        parent: null,
        children: [],
        links: [],
        attachments: [],
        history: [],
      },
      // an item with a nameplate photo, a manual PDF and a zip; the description
      // was read from the photo by an agent (an AI guess), the title is Flynn's
      'FT-7': {
        id: 'FT-7',
        kind: 'task',
        v: 'v:3',
        title: 'Synthetic generator nameplate',
        created: T0,
        updated: T0 + 60_000,
        closed: null,
        provenance: { by: 'flynn', prov: 'flynn' },
        fields: [
          { name: 'title', type: 'text', value: 'Synthetic generator nameplate', prov: 'flynn' },
          { name: 'description', type: 'text', value: 'Rated 3000 W, model SYN-3000', prov: 'agent' },
          { name: 'status', type: 'enum', value: 'todo', prov: 'flynn' },
          { name: 'tags', type: 'list', value: ['generator'], prov: 'flynn' },
        ],
        parent: null,
        children: [],
        links: [],
        attachments: [
          { link: 'LK-1', hash: HASH_PHOTO, filename: 'plate.jpg', caption: 'left side', mime: 'image/jpeg', size: 204_800, inline: true },
          { link: 'LK-2', hash: HASH_PDF, filename: 'manual.pdf', caption: null, mime: 'application/pdf', size: 3_145_728, inline: true },
          { link: 'LK-3', hash: HASH_ZIP, filename: 'backup.zip', caption: null, mime: 'application/zip', size: 512, inline: false },
        ],
        history: [],
      },
      // a question waiting for Flynn (FT-657): choices and the AI's pick go in the
      // answer card; a claim, two comments (one Flynn's) and a status change
      'FT-25': {
        id: 'FT-25',
        kind: 'question',
        v: 'v:4',
        title: 'Synthetic battery setup: pair locally or keep cloud polling',
        created: T0,
        updated: T0 + 7_200_000,
        closed: null,
        provenance: { by: 'claude', prov: 'agent' },
        claim: { by: 'claude', until: T0 + 9_000_000 },
        category_label: 'Synthetic Power',
        area_label: 'Synthetic',
        category_labels: { synthetic: 'Synthetic', 'synthetic.power': 'Synthetic Power' },
        fields: [
          { name: 'subject', type: 'text', value: 'Synthetic battery setup: pair locally or keep cloud polling', prov: 'agent' },
          { name: 'status', type: 'enum', value: 'asked', prov: 'agent' },
          { name: 'priority', type: 'enum', value: 'high', prov: 'flynn' },
          { name: 'category', type: 'text', value: 'synthetic.power', prov: 'agent' },
          { name: 'tags', type: 'list', value: ['battery', 'synthetic'], prov: 'flynn' },
          { name: 'waiting_on', type: 'text', value: 'owner', prov: 'agent' },
          { name: 'due', type: 'date', value: '2026-01-15', prov: 'flynn' },
          { name: 'choices', type: 'list', value: ['Pair the synthetic battery locally', 'Keep synthetic cloud polling'], prov: 'agent' },
          { name: 'recommendation', type: 'text', value: 'A: stays local when the line is down', prov: 'agent' },
          { name: 'body', type: 'markdown', value: 'Pair the **synthetic** battery and check the fallback.', prov: 'agent' },
        ],
        parent: { id: 'FT-9', kind: 'epic', title: 'Synthetic upkeep' },
        children: [],
        links: [],
        attachments: [],
        comments: [
          { no: 1, t: T0 + 60_000, by: 'flynn', prov: 'flynn', body: 'Moved the synthetic box off the charger.' },
          { no: 2, t: T0 + 3_600_000, by: 'claude', prov: 'agent', body: 'Read the synthetic packs again.' },
        ],
        history: [
          { seq: 12, t: T0 + 7_200_000, by: 'claude', prov: 'agent', what: 'changed', fields: ['status'], why: [] },
          { seq: 11, t: T0, by: 'claude', prov: 'agent', what: 'created', fields: [], why: [] },
        ],
      },
      // an agent run (FT-658): Flynn, then four entries in a row by claude
      // (three comments and a status change), then Flynn again, then one
      // comment by desk-a that shows on its own
      'FT-26': {
        id: 'FT-26',
        kind: 'task',
        v: 'v:2',
        title: 'Synthetic pump: check the float switch',
        created: T0,
        updated: T0 + 3_000_000,
        closed: null,
        provenance: { by: 'flynn', prov: 'flynn' },
        fields: [
          { name: 'subject', type: 'text', value: 'Synthetic pump: check the float switch', prov: 'flynn' },
          { name: 'status', type: 'enum', value: 'doing', prov: 'agent' },
        ],
        parent: null,
        children: [],
        links: [],
        attachments: [],
        comments: [
          { no: 1, t: T0 + 60_000, by: 'flynn', prov: 'flynn', body: 'The synthetic pump hums but does not start.' },
          { no: 2, t: T0 + 120_000, by: 'claude', prov: 'agent', body: 'Reading the synthetic wiring sheet.' },
          { no: 3, t: T0 + 300_000, by: 'claude', prov: 'agent', body: 'The synthetic float switch reads open.' },
          { no: 4, t: T0 + 1_200_000, by: 'claude', prov: 'agent', body: 'Ordered a synthetic spare switch.' },
          { no: 5, t: T0 + 1_800_000, by: 'flynn', prov: 'flynn', body: 'Fitted the synthetic spare.' },
          { no: 6, t: T0 + 3_000_000, by: 'desk-a', prov: 'agent', body: 'Synthetic pump runs again.' },
        ],
        history: [
          { seq: 21, t: T0 + 600_000, by: 'claude', prov: 'agent', what: 'changed', fields: ['status'], why: [] },
          { seq: 20, t: T0, by: 'flynn', prov: 'flynn', what: 'created', fields: [], why: [] },
        ],
      },
      // history with old → new values, tags as chips, connected tickets with
      // their kind and status (FT-673)
      'FT-27': {
        id: 'FT-27',
        kind: 'task',
        v: 'v:6',
        title: 'Synthetic shed light: wire the switch',
        created: T0,
        updated: T0 + 300_000,
        closed: null,
        provenance: { by: 'flynn', prov: 'flynn' },
        category_label: 'Synthetic Power',
        area_label: 'Synthetic',
        category_labels: { synthetic: 'Synthetic', 'synthetic.power': 'Synthetic Power' },
        fields: [
          { name: 'subject', type: 'text', value: 'Synthetic shed light: wire the switch', prov: 'flynn' },
          { name: 'status', type: 'enum', value: 'todo', prov: 'agent' },
          { name: 'priority', type: 'enum', value: 'high', prov: 'agent' },
          { name: 'category', type: 'text', value: 'synthetic.power', prov: 'flynn' },
          { name: 'tags', type: 'list', value: ['ui-test', 'scratch'], prov: 'flynn' },
          { name: 'body', type: 'markdown', value: 'Wire the **synthetic** switch.', prov: 'flynn' },
        ],
        parent: { id: 'FT-9', kind: 'epic', title: 'Synthetic upkeep', status: 'active', closed: false },
        children: [{ id: 'FT-3', kind: 'task', title: 'Buy synthetic filter', status: 'done', closed: true }],
        links: [
          { link: 'LK-3', ty: 'blocks', dir: 'out', says: 'blocks', removable: true, id: 'FT-2', kind: 'task', title: 'Replace the synthetic porch light', status: 'doing', closed: false },
          { link: 'LK-4', ty: 'relates', dir: 'in', says: 'relates to', removable: true, id: 'FT-28', kind: 'bug', title: 'Synthetic breaker trips', status: 'confirmed', closed: false },
          { link: 'LK-5', ty: 'references', dir: 'out', says: 'references', removable: true, ref: 'url:https://example.test/wiring', external: true },
        ],
        attachments: [],
        comments: [{ no: 1, t: T0 + 30_000, by: 'flynn', prov: 'flynn', body: 'The synthetic switch is in the box.' }],
        history: [
          { seq: 36, t: T0 + 300_000, by: 'flynn', prov: 'flynn', what: 'kind_changed', fields: [], changes: [{ field: 'kind', from: 'bug', to: 'task' }], why: [] },
          { seq: 35, t: T0 + 240_000, by: 'flynn', prov: 'flynn', what: 'changed', fields: ['body'], changes: [{ field: 'body', edited: true }], why: [] },
          {
            seq: 34,
            t: T0 + 180_000,
            by: 'flynn',
            prov: 'flynn',
            what: 'tagged',
            fields: ['tags'],
            changes: [{ field: 'tags', added: ['ui-test', 'scratch'], removed: [] }],
            why: [],
          },
          {
            seq: 33,
            t: T0 + 120_000,
            by: 'flynn',
            prov: 'flynn',
            what: 'changed',
            fields: ['category'],
            changes: [{ field: 'category', from: null, to: 'synthetic.power', from_label: null, to_label: 'Synthetic Power' }],
            why: [],
          },
          {
            seq: 32,
            t: T0 + 60_000,
            by: 'claude',
            prov: 'agent',
            what: 'changed',
            fields: ['status', 'priority'],
            changes: [
              { field: 'status', from: 'backlog', to: 'todo' },
              { field: 'priority', from: null, to: 'high' },
            ],
            why: [],
          },
          { seq: 31, t: T0, by: 'flynn', prov: 'flynn', what: 'created', fields: [], changes: [], why: [] },
        ],
      },
      'FT-5': {
        id: 'FT-5',
        kind: 'idea',
        v: 'v:1',
        title: 'A synthetic idea',
        created: T0,
        updated: T0,
        closed: null,
        provenance: { by: 'flynn', prov: 'flynn' },
        fields: [{ name: 'title', type: 'text', value: 'A synthetic idea' }],
        parent: null,
        children: [],
        links: [],
        history: [],
      },
      'FT-6': {
        id: 'FT-6',
        kind: 'task',
        v: 'v:3',
        title: 'A synthetic finished task',
        created: T0,
        updated: T0,
        closed: { t: T0, by: 'flynn' },
        provenance: { by: 'flynn', prov: 'flynn' },
        fields: [{ name: 'title', type: 'text', value: 'A synthetic finished task' }],
        parent: null,
        children: [],
        links: [],
        history: [],
      },
      // an epic with many children (FT-663): its Links tab is taller than the pane
      'FT-70': {
        id: 'FT-70',
        kind: 'epic',
        v: 'v:1',
        title: 'Synthetic epic with many parts',
        created: T0,
        updated: T0,
        closed: null,
        provenance: { by: 'flynn', prov: 'flynn' },
        fields: [{ name: 'title', type: 'text', value: 'Synthetic epic with many parts', prov: 'flynn' }],
        parent: null,
        children: Array.from({ length: 30 }, (_, k) => ({ id: `FT-${71 + k}`, kind: 'task', title: `Synthetic part ${k + 1}` })),
        links: [],
        attachments: [],
        history: [],
      },
    },
    itemFail: false,
    readMeLog: [],
    readMeRefuse: null,
    uploads: new Map(),
    uploadRefuse: [],
    captured: new Map(),
    handoffs: [],
    handoffMode: 'ok',
    captureLog: [],
    captureRefuse: [],
    captureConflict: [],
    pageSize: 0,
    indexGate: null,
    laterPageGate: null,
    events: [],
    eventsRetryMs: null,
    approvals: { record: null, thisDevice: true, allow: [], challenge: null, decided: [] },
    smart: { filters: [], runs: {}, truncated: {} },
    smartFail: 0,
    commands: [],
    plans: new Map(),
    receipts: new Map(),
    planRefuse: null,
    categories: null,
    ownerPlans: new Map(),
    ownerApplied: [],
    storedFiles: {},
    loose: { files: [], total: 0, never: 0, hidden: 0 },
    marks: newMarks(),
    notes: [],
    loseAnswer: new Set(),
    loseAnswerAs: null,
    ...over,
  };
}

/** The part of an item page answer the mock's command route changes (FT-542). */
export interface MockAttachment {
  link: string;
  hash: string;
  filename: string;
  caption: string | null;
  size: number;
  mime: string;
  inline: boolean;
}

export interface MockDetail {
  attachments?: MockAttachment[];
  kind?: string;
  children?: { id: string; kind: string; title: string | null }[];
  v: string;
  title: string | null;
  updated: number;
  closed: { t: number; by: string } | null;
  fields: { name: string; type: string; value: unknown; prov?: string | null }[];
  comments?: { no: number; t: number; by: string; prov: string; body: string }[];
  parent?: MockPeer | null;
  links?: MockLink[];
}

interface MockPeer {
  id: string;
  kind: string;
  title: string | null;
  status: string | null;
  closed: boolean;
}

type MockLink = Partial<MockPeer> & { link: string; ty: string; dir: 'out' | 'in'; says: string; removable: boolean; ref?: string; external?: boolean };

/** What a ticket may be linked to, as the server lists it (portal_item.rs link_choices, FT-690). */
const LINK_CHOICES = [
  { ty: 'blocks', dir: 'out', says: 'blocks', ends: ['FT'] },
  { ty: 'blocks', dir: 'in', says: 'blocked by', ends: ['FT'] },
  { ty: 'fixes', dir: 'out', says: 'fixes', ends: ['FT'] },
  { ty: 'fixes', dir: 'in', says: 'fixed by', ends: ['FT'] },
  { ty: 'relates', dir: 'out', says: 'relates to', ends: ['FT', 'CDX'] },
  { ty: 'duplicates', dir: 'out', says: 'duplicates', ends: ['FT'] },
  { ty: 'duplicates', dir: 'in', says: 'duplicated by', ends: ['FT'] },
  { ty: 'references', dir: 'out', says: 'references', ends: ['CDX'] },
  { ty: 'references', dir: 'in', says: 'referenced by', ends: ['CDX'] },
];

/** An item as the other end of a link or a parent. */
function peerOf(state: MockState, id: unknown): MockPeer | null {
  const it = state.items.find((x) => x.id === id);
  const d = detailOf(state, id);
  if (!it && !d) return null;
  return { id: String(id), kind: (it?.kind ?? d?.kind)!, title: it?.title ?? d?.title ?? null, status: it?.status ?? null, closed: !!d?.closed };
}

/** The open tickets that block `id`, by its page's links; none for a closed ticket (portal_find.rs blockers_of). */
function blockersOf(state: MockState, id: string): MockPeer[] {
  const d = detailOf(state, id);
  if (!d || d.closed) return [];
  return (d.links ?? []).flatMap((l) => {
    const p = l.ty === 'blocks' && l.dir === 'in' ? peerOf(state, l.id) : null;
    return p && !p.closed ? [p] : [];
  });
}

/** A changed item brings the tickets it blocks in the next delta too (portal_find.rs touched_since). */
function touchBlocked(state: MockState, id: unknown) {
  for (const it of state.items) if (detailOf(state, it.id)?.links?.some((l) => l.ty === 'blocks' && l.dir === 'in' && l.id === id)) it.seq = state.head;
}

/** Every link one item page shows that the named record is. */
const withLink = (state: MockState, link: unknown): MockDetail[] =>
  Object.values(state.detail as Record<string, MockDetail>).filter((d) => d.links?.some((l) => l.link === link));

/**
 * A link, unlink or move the server would not take, as its answer (status,
 * body), or the preview row of one it would. The words are the server's own
 * (crates/flynnos-items/src/plan.rs, crates/flynnos-links/src/check.rs).
 */
function planLink(state: MockState, op: Record<string, unknown>, i: number, handles: ReadonlySet<unknown>): { refuse: [number, unknown] } | { row: Record<string, unknown>; warn?: string } {
  const no = (code: string, at: string, message: string): { refuse: [number, unknown] } => ({
    refuse: [422, { error: code, message: '1 problem(s); nothing was written', problems: [{ path: `/ops/${i}${at}`, code, message }] }],
  });
  if (op.op === 'unlink') {
    if (withLink(state, op.link).length === 0) return no('conflict', '/link', `link ${String(op.link)} is already removed`);
    return { row: { i, op: 'unlink', link: op.link } };
  }
  if (op.op === 'move') {
    const d = detailOf(state, op.id);
    if (!d || op.expected_version !== d.v) return { refuse: [409, { error: 'conflict', problems: [] }] };
    if (d.closed) return no('illegal_state', '/id', `${d.id} is closed and cannot be changed`);
    const to = op.parent === null ? null : peerOf(state, op.parent);
    if (to?.closed) return no('illegal_state', '/parent', `${to.id} is closed`);
    return { row: { i, op: 'move', id: d.id, from_parent: d.parent?.id ?? null, to_parent: to?.id ?? null } };
  }
  const { from, to, type } = op as { from: string; to: string; type: string };
  const end = peerOf(state, from);
  // the far end may be an item this same plan makes, named by its handle
  if (!end || !(handles.has(to) || peerOf(state, to))) return no('not_found', '/from', `${from} does not exist`);
  if (end.closed) return no('illegal_state', '/id', `${from} is closed and cannot be changed`);
  const has = (a: string, b: string) => detailOf(state, a)?.links?.some((l) => l.ty === type && l.id === b && l.dir === 'out') || detailOf(state, b)?.links?.some((l) => l.ty === type && l.id === a && l.dir === 'in');
  if (has(from, to) || (type === 'relates' && has(to, from))) return { row: { i, op: 'link', no_change: true }, warn: `${from} already has this ${type} link` };
  if (type === 'blocks' && has(to, from)) return no('cycle', '', `a blocks link from ${from} to ${to} would make a cycle`);
  return { row: { i, op: 'link', from, type, to } };
}

/** Write a link, unlink or move the plan took, on every page it shows on. */
function applyLink(state: MockState, op: Record<string, unknown>, link: string) {
  if (op.op === 'unlink') {
    const blocked = withLink(state, op.link).filter((d) => d.links?.some((l) => l.link === op.link && l.ty === 'blocks' && l.dir === 'in'));
    state.head += 1;
    for (const it of state.items) if (blocked.includes(detailOf(state, it.id)!)) it.seq = state.head;
    for (const d of withLink(state, op.link)) d.links = d.links?.filter((l) => l.link !== op.link);
    return;
  }
  if (op.op === 'move') {
    const d = detailOf(state, op.id)!;
    d.parent = op.parent === null ? null : peerOf(state, op.parent);
    d.v = `v:${Number(d.v.slice(2)) + 1}`;
    return;
  }
  for (const [dir, here, there] of [
    ['out', op.from, op.to],
    ['in', op.to, op.from],
  ] as const) {
    const says = LINK_CHOICES.find((c) => c.ty === op.type && (c.dir === dir || c.ty === 'relates'))!.says;
    detailOf(state, here)?.links?.push({ link, ty: String(op.type), dir, says, removable: true, ...peerOf(state, there)! });
  }
  if (op.type === 'blocks') {
    state.head += 1;
    touchBlocked(state, op.from);
  }
}

function detailOf(state: MockState, id: unknown): MockDetail | undefined {
  return typeof id === 'string' ? (state.detail[id] as MockDetail | undefined) : undefined;
}

/** The item page answer that holds attachment link `link`. */
function holderOf(state: MockState, link: unknown): MockDetail | undefined {
  return Object.values(state.detail as Record<string, MockDetail>).find((d) => d.attachments?.some((a) => a.link === link));
}

/** Apply one update, close or reopen to an item page answer, as Flynn on the Portal. */
/** The status choices a kind has in the mock's registry (none when it lists none). */
function statusesOf(registry: unknown, kind: string): string[] {
  const kinds = (registry as { kinds?: { name: string; fields: { name: string; options?: string[] }[] }[] } | null)?.kinds ?? [];
  return kinds.find((k) => k.name === kind)?.fields.find((f) => f.name === 'status')?.options ?? [];
}

function applyToDetail(d: MockDetail, op: Record<string, unknown>, registry: unknown) {
  if (op.op === 'close') d.closed = { t: T0 + 7_200_000, by: 'flynn' };
  if (op.op === 'reopen') d.closed = null;
  const status = d.fields.find((f) => f.name === 'status');
  if ((op.op === 'close' || op.op === 'reopen') && op.status && status) status.value = op.status;
  for (const [name, value] of Object.entries((op.set ?? {}) as Record<string, unknown>)) {
    if (name === 'kind') {
      // as the server does: a status the new kind does not have moves to its first one
      d.kind = String(value);
      const opts = statusesOf(registry, d.kind);
      const st = d.fields.find((x) => x.name === 'status');
      if (st && opts.length > 0 && !opts.includes(String(st.value))) {
        st.value = opts[0];
        st.prov = 'flynn';
      }
      continue;
    }
    const f = d.fields.find((x) => x.name === name);
    if (f) {
      f.value = value;
      f.prov = 'flynn';
    } else {
      d.fields.push({ name, type: Array.isArray(value) ? 'list' : 'text', value, prov: 'flynn' });
    }
    if (name === 'title' || name === 'subject') d.title = String(value);
  }
  for (const name of (op.unset ?? []) as string[]) d.fields = d.fields.filter((x) => x.name !== name);
  d.v = `v:${Number(d.v.slice(2)) + 1}`;
  d.updated = T0 + 7_200_000;
}

function json(route: Route, status: number, body: unknown) {
  return route.fulfill({
    status,
    contentType: 'application/json',
    headers: { 'cache-control': 'no-store' },
    body: JSON.stringify(body),
  });
}

/** Why the server's capture route would refuse this body (its `kind`), or null (find.rs). */
function captureProblem(b: Record<string, unknown>): string | null {
  const text = (v: unknown) => typeof v === 'string';
  const none = (v: unknown) => v === undefined || v === null;
  const known = ['subject', 'idempotency_key', 'body', 'tags', 'as'];
  if (Object.keys(b).some((k) => !known.includes(k))) return 'json';
  if (!text(b.subject) || !text(b.idempotency_key)) return 'json';
  if (!(none(b.body) || text(b.body)) || !(none(b.as) || text(b.as))) return 'json';
  const tags = none(b.tags) ? [] : b.tags;
  if (!Array.isArray(tags) || !tags.every(text)) return 'json';
  if (!none(b.as) && b.as !== 'note') return 'as';
  const note = b.as === 'note';
  const length = (v: unknown) => [...String(v)].length;
  const subject = String(b.subject).trim();
  if (!subject || length(subject) > (note ? 2000 : 80)) return 'subject';
  if (note && !none(b.body)) return 'body';
  if (!none(b.body) && length(String(b.body).trim()) > 20_000) return 'body';
  if (tags.length > 16 || tags.some((t) => !t || length(t) > 40)) return 'tags';
  return /^[!-~]{8,128}$/.test(String(b.idempotency_key)) ? null : 'idempotency_key';
}

/** What the browser's own client data says, so the mock can check it. */
function clientData(s: string): { type: string; challenge: string; origin: string } {
  return JSON.parse(fromB64(s)) as { type: string; challenge: string; origin: string };
}

/** The file is forgotten: every item and article that lists it says so. */
function forgetStored(state: MockState, hex: string) {
  const forgotten = { at: T0 + 7_200_000 };
  const stored = state.storedFiles[hex];
  // a copy: a spec may share one object between its tests
  if (stored) state.storedFiles[hex] = { ...stored, forgotten };
  if (state.loose) {
    state.loose.files = state.loose.files.filter((f) => f.blob !== `blob:sha256:${hex}`);
    state.loose.total = state.loose.files.length;
    state.loose.never = state.loose.files.filter((f) => f.never_used).length;
  }
  type Version = { blob: string; forgotten?: { at: number } };
  type Detail = { attachments?: { hash: string; inline: boolean; forgotten?: { at: number } }[]; article?: { files: (Version & { older: Version[] })[] } };
  for (const d of Object.values(state.detail as Record<string, Detail>)) {
    for (const a of d.attachments ?? []) if (a.hash === hex) Object.assign(a, { forgotten, inline: false });
    for (const v of (d.article?.files ?? []).flatMap((f) => [f, ...f.older])) if (v.blob === `blob:sha256:${hex}`) v.forgotten = forgotten;
  }
}

/**
 * Install the mock on a page. `/build` and `/health` fall through to the
 * static stand-in (scripts/serve-dist.mjs). Returns the state so a test can
 * look at what was sent, or change who is signed in.
 */
export async function mockApi(page: Page, state: MockState = newState()): Promise<MockState> {
  /** Plans the ticket page made: their apply changes the item page's answer. */
  let planNo = 0;
  const pagePlans = new Set<string>();
  /** Every apply key used: the plan it was for and what that wrote. Kept past the plan, as the server keeps it in the ledger. */
  const applied = new Map<string, { plan: string; receipt: string; created: string[] }>();
  /** Plans of Codex article edits (FT-1036), by plan id. */
  const codexPlans = new Map<string, Record<string, unknown>>();
  /** The last attachment link number given out. */
  let linkNo = 900;
  page.on('request', (r) => {
    state.urls.push(r.url());
    const body = r.postData();
    if (body) state.bodies.push(body);
  });

  const challenge = (): { id: string; value: string } => {
    state.seq += 1;
    const id = `ch-${state.seq}`;
    const value = b64(`synthetic-challenge-${state.seq}-0123456789abcdef`);
    state.challenges.set(id, value);
    return { id, value };
  };

  const requestOptions = () => {
    const c = challenge();
    const allow = state.discoverable ? [] : state.allowIds.map((id) => ({ type: 'public-key', id }));
    state.lastAllow = allow.map((a) => a.id);
    return {
      challenge_id: c.id,
      publicKey: {
        challenge: c.value,
        rpId: RP_ID,
        timeout: 60000,
        userVerification: 'required',
        allowCredentials: allow,
      },
    };
  };

  const creationOptions = () => {
    const c = challenge();
    return {
      challenge_id: c.id,
      publicKey: {
        rp: { id: RP_ID, name: 'FlynnOS Portal' },
        user: { id: b64('flynn-owner'), name: 'flynn', displayName: 'Flynn' },
        challenge: c.value,
        pubKeyCredParams: [
          { type: 'public-key', alg: -7 },
          { type: 'public-key', alg: -8 },
        ],
        timeout: 60000,
        attestation: 'none',
        authenticatorSelection: {
          residentKey: state.discoverable ? 'required' : 'preferred',
          requireResidentKey: state.discoverable,
          userVerification: 'required',
        },
        excludeCredentials: [],
      },
    };
  };

  /** Check an assertion or attestation answer the way the server would look at it. */
  const checkAnswer = (body: Record<string, string>, type: 'webauthn.get' | 'webauthn.create'): string | null => {
    const want = state.challenges.get(body.challenge_id ?? '');
    if (!want) return 'unknown_challenge';
    const cd = clientData(body.client_data_json ?? '');
    if (cd.type !== type) return 'wrong_type';
    if (cd.challenge !== want) return 'wrong_challenge';
    if (!cd.origin.startsWith('http://localhost')) return 'wrong_origin';
    state.challenges.delete(body.challenge_id ?? '');
    return null;
  };

  // the change stream: an empty, valid stream while signed in (the stand-in
  // server would answer 401 and the page would re-check the session)
  // every frame carries an id, so a reconnect sends Last-Event-ID
  let eventId = 0;
  /** What each capture key was first sent with, to tell a replay from a reused key. */
  const capturedAs = new Map<string, string>();
  await page.route((url) => url.pathname === '/events', async (route) => {
    if (!state.signedIn) return json(route, 401, { error: 'sign_in_required' });
    const retry = state.eventsRetryMs === null ? '' : `retry: ${state.eventsRetryMs}\n\n`;
    const frames = state.events.splice(0).map((f) => `id: ${++eventId}\n${f}`).join('');
    return route.fulfill({ status: 200, contentType: 'text/event-stream', body: `${retry}${frames}: synthetic\n\n` });
  });

  await page.route('**/api/v1/**', async (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname.replace('/api/v1', '');
    if (path === '/build' || path === '/health') return route.fallback();
    state.calls.push(`${req.method()} ${path}`);
    // a file's raw bytes, never JSON (FT-676): name and key are headers
    if (path === '/upload' && req.method() === 'POST') {
      if (!state.signedIn) return json(route, 401, { error: 'sign_in_required' });
      const h = req.headers();
      const name = decodeURIComponent(h['x-flynn-filename'] ?? '');
      const key = h['x-flynn-key'] ?? '';
      if (!name || key.length < 8) return json(route, 400, { error: 'bad_name' });
      const no = state.uploadRefuse.findIndex((r) => r.name === name);
      if (no >= 0) {
        const [r] = state.uploadRefuse.splice(no, 1);
        return json(route, r!.status, { error: r!.error });
      }
      const text = req.postDataBuffer()?.toString('utf8') ?? '';
      const hash = (state.uploads.size + 1).toString(16).padStart(64, 'e');
      state.uploads.set(hash, { name, text, key });
      return json(route, 200, { ok: true, blob: `blob:sha256:${hash}`, size: text.length, mime: 'text/plain', filename: name });
    }
    const body = req.method() === 'POST' ? (JSON.parse(req.postData() || '{}') as Record<string, string>) : {};

    const deny = async () => {
      if (state.signedIn) return false;
      await json(route, 401, { error: 'sign_in_required' });
      return true;
    };
    if (req.method() === 'POST' && req.headers()['content-type'] !== 'application/json') {
      return json(route, 415, { error: 'json_only' });
    }

    if (req.method() === 'GET' && path.startsWith('/smart/')) {
      if (await deny()) return;
      if (state.smartFail) return json(route, state.smartFail, { error: 'unavailable' });
      const id = decodeURIComponent(path.slice('/smart/'.length));
      const def = state.smart.filters.find((f) => f.id === id);
      if (!def) return json(route, 404, { error: 'not_found' });
      const rows = state.smart.runs[id] ?? [];
      return json(route, 200, {
        id,
        label: def.label,
        total: rows.length,
        truncated: state.smart.truncated[id] ?? false,
        rows: rows.map((i) => ({ id: i.id, kind: i.kind, title: i.title, status: i.status, tags: i.tags, updated: i.updated, v: i.v })),
      });
    }

    if (req.method() === 'GET' && path.startsWith('/blob/')) {
      if (await deny()) return;
      const hash = decodeURIComponent(path.slice('/blob/'.length));
      if (!/^[0-9a-f]{64}$/.test(hash)) return json(route, 400, { error: 'bad_hash' });
      const up = state.uploads.get(hash);
      const on = Object.values(state.detail as Record<string, MockDetail>).flatMap((d) => d.attachments ?? []).find((a) => a.hash === hash);
      const f = up && on ? { type: on.inline ? 'text/plain; charset=utf-8' : 'application/octet-stream', disposition: on.inline ? 'inline' : 'attachment', body: up.text } : BLOBS[hash];
      if (!f) return json(route, 404, { error: 'not_found' });
      return route.fulfill({
        status: 200,
        headers: {
          'content-type': f.type,
          'content-disposition': f.disposition,
          'x-content-type-options': 'nosniff',
          'content-security-policy': "default-src 'none'; sandbox",
          'cache-control': 'private, no-store',
        },
        body: f.body,
      });
    }

    const readMe = /^\/items\/([A-Z]{1,3}-[0-9]{1,12})\/read-me$/.exec(path);
    if (req.method() === 'POST' && readMe) {
      if (await deny()) return;
      const id = readMe[1]!;
      state.readMeLog.push({ id, blob: body.blob, key: body.idempotency_key ?? '' });
      if (state.readMeRefuse) return json(route, state.readMeRefuse.status, { error: state.readMeRefuse.error });
      const found = state.detail[id] as { fields: { name: string; type: string; value: unknown; prov?: string | null }[] } | undefined;
      if (!found) return json(route, 404, { error: 'not_found' });
      // the server marks the item with the tag, as the real route does
      const tags = found.fields.find((f) => f.name === 'tags');
      if (tags && Array.isArray(tags.value)) {
        if (!tags.value.includes('read-me')) tags.value = [...tags.value, 'read-me'];
      } else {
        found.fields.push({ name: 'tags', type: 'list', value: ['read-me'], prov: 'flynn' });
      }
      return json(route, 200, { ok: true, applied: 1 });
    }

    if (req.method() === 'GET' && path.startsWith('/items/')) {
      if (await deny()) return;
      if (state.itemFail) return json(route, 500, { error: 'internal' });
      const id = decodeURIComponent(path.slice('/items/'.length));
      if (!/^[A-Z]{1,3}-[0-9]{1,12}$/.test(id)) return json(route, 400, { error: 'bad_id' });
      // an old version of a Codex article (C6): only at=N is taken
      const q = new URL(req.url()).search;
      if (q) {
        const at = /^\?at=([1-9][0-9]{0,8})$/.exec(q)?.[1];
        if (!at) return json(route, 400, { error: 'bad_query' });
        const old = state.detailAt?.[`${id}@${at}`];
        return old ? json(route, 200, old) : json(route, 404, { error: 'not_found' });
      }
      const found = state.detail[id];
      // a ticket's answer says what it may be linked to; an article's does not
      if (found && id.startsWith('FT-')) return json(route, 200, { link_choices: LINK_CHOICES, blocked_by: blockersOf(state, id), other_blockers: 0, ...(found as object) });
      return found ? json(route, 200, found) : json(route, 404, { error: 'not_found' });
    }

    // The Codex landing (FT-1030). The real route is crates/flynnosd/src/portal_codex.rs: one card per
    // article; here a card per article row of the index, with no picture and no claims (synthetic).
    if (path === '/codex' && req.method() === 'GET') {
      if (await deny()) return;
      const q = (new URL(req.url()).searchParams.get('q') ?? '').toLowerCase();
      const cards = state.items
        .filter((i) => i.kind === 'article')
        .map((i) => ({
          id: i.id, v: i.v, title: i.title, type: 'manual', area: 'generator', why: null, tags: i.tags ?? [],
          pinned: false, favorite: false, updated: i.updated, by: 'synthetic-agent', hero: null,
          changed_since_pin: (state.detail[i.id] as { article?: { changed_since_pin?: string } } | undefined)?.article?.changed_since_pin ?? null,
          photos: 0, pdfs: 0, files: 0, claims: [], review: 'unchecked',
        }));
      const words = q.split(/\s+/).filter(Boolean);
      const hits = cards.filter((c) => words.every((w) => String(c.title).toLowerCase().includes(w)));
      return json(route, 200, {
        count: cards.length, waiting_files: state.loose?.never ?? 0, removed_files: state.loose ? state.loose.total - state.loose.never : 0, cards,
        ...(q ? { search: { query: q, count: hits.length, hits: hits.map((c) => ({ id: c.id, snippet: null })), partial: false, ignored: null, searched_as_words: null } } : {}),
      });
    }

    // Notes (FT-863). The real routes are crates/flynnosd/src/portal_notes.rs and the command route.
    if (path === '/notes' && req.method() === 'GET') {
      if (await deny()) return;
      const q = new URL(req.url()).searchParams;
      const who = q.get('who') ?? 'all';
      const archived = q.get('archived') === '1';
      const about = q.get('about');
      const notes = state.notes.filter((n) => {
        if (Boolean(n.archived) !== archived) return false;
        if (about && !((n.about ?? []) as { id: string }[]).some((a) => a.id === about)) return false;
        if (who === 'mine') return n.mine === true;
        if (who === 'agents') return n.mine !== true;
        if (who === 'for_me') return n.mine !== true && n.for === 'flynn';
        return true;
      });
      return json(route, 200, { count: notes.length, truncated: false, notes, tags: [] });
    }
    if (path.startsWith('/notes/') && req.method() === 'GET') {
      if (await deny()) return;
      const n = state.notes.find((x) => x.id === decodeURIComponent(path.slice('/notes/'.length)));
      return n ? json(route, 200, n) : json(route, 404, { error: 'not_found' });
    }

    // Flynn's marks (FT-716). The real routes are crates/flynnosd/src/portal_marks.rs and the command route.
    if (path === '/marks' && req.method() === 'GET') {
      if (await deny()) return;
      const m = state.marks;
      if (!m.on) return json(route, 404, { error: 'not_found' });
      if (m.down) return route.abort('failed');
      if (m.status) return json(route, m.status, { error: 'unavailable' });
      const t = new URL(req.url()).searchParams.get('target');
      const marks = m.list.filter((x) => !t || x.target === t).sort((a, b) => b.created_ms - a.created_ms);
      return json(route, 200, { count: marks.length, truncated: false, marks });
    }
    // Codex edit view (FT-1036): one update of an article, pinned to the page's version (a rollback, C6, goes to the command route below)
    const cdxEnv = body as unknown as { mode?: string; ops?: Record<string, unknown>[]; plan_id?: string };
    if (path === '/command' && req.method() === 'POST' && (cdxEnv.ops?.some((op) => String(op.id ?? '').startsWith('CDX-') && op.op !== 'rollback_article') || (cdxEnv.plan_id && codexPlans.has(cdxEnv.plan_id)))) {
      if (await deny()) return;
      state.commands.push(cdxEnv as Record<string, unknown>);
      type Cdx = { v: string; title: string; article: { current: number; why: string | null; body: string | null; claims: Record<string, unknown>[] } };
      if (cdxEnv.mode === 'plan') {
        const op = cdxEnv.ops![0]!;
        const d = state.detail[String(op.id)] as Cdx | undefined;
        if (!d) return json(route, 404, { error: 'not_found' });
        if (op.expected_version !== d.v) return json(route, 409, { error: 'conflict', problems: [] });
        planNo += 1;
        const id = `pl-${planNo}`;
        codexPlans.set(id, op);
        return json(route, 200, { ok: true, plan_id: id, expires_in_s: 900, digest: 'd', counts: { update: 1 }, preview: [], warnings: [] });
      }
      const op = codexPlans.get(cdxEnv.plan_id ?? '');
      if (!op) return json(route, 404, { error: 'plan_not_found', problems: [] });
      codexPlans.delete(cdxEnv.plan_id ?? '');
      const d = state.detail[String(op.id)] as Cdx;
      if (op.expected_version !== d.v) return json(route, 409, { error: 'conflict', problems: [] });
      const set = (op.set ?? {}) as Record<string, unknown>;
      if (typeof set.title === 'string') d.title = set.title;
      if ('why' in set) d.article.why = set.why as string;
      if ('cover' in set) (d.article as Record<string, unknown>).cover = set.cover;
      if ('body' in set) d.article.body = set.body as string;
      if (Array.isArray(set.claims)) {
        // the server numbers a new claim after the highest id it has had
        let top = Math.max(0, ...[...d.article.claims, ...set.claims].map((c) => Number(String((c as { id?: string }).id ?? 'c0').slice(1)) || 0));
        d.article.claims = (set.claims as Record<string, unknown>[]).map((c) => ({ applies: {}, source: null, at: null, ...c, id: c.id ?? `c${(top += 1)}` }));
      }
      for (const f of (op.unset ?? []) as string[]) {
        if (f === 'claims') d.article.claims = [];
        else (d.article as Record<string, unknown>)[f] = null;
      }
      d.article.current += 1;
      d.v = `v:${d.article.current}`;
      return json(route, 200, { ok: true, receipt: `rc-cdx-${planNo}`, created: [] });
    }

    const markEnv = body as unknown as { mode?: string; ops?: Record<string, unknown>[]; plan_id?: string; idempotency_key?: string };
    if (
      path === '/command' &&
      req.method() === 'POST' &&
      (markEnv.ops?.some((op) => op.kind === 'mark' || String(op.id ?? '').startsWith('MK-')) || (markEnv.plan_id && state.marks.plans.has(markEnv.plan_id)))
    ) {
      if (await deny()) return;
      const m = state.marks;
      if (m.down) return route.abort('failed');
      if (m.status) return json(route, m.status, { error: 'unavailable' });
      const key = markEnv.idempotency_key ?? '';
      m.sent += 1;
      const answer = (status: number, out: Record<string, unknown>) => {
        if (status === 200 && m.lose > 0) {
          m.lose -= 1;
          return route.abort('failed');
        }
        return json(route, status, out);
      };
      const kept = m.keys.get(key);
      if (kept) return answer(200, { ...kept, replayed: true });
      if (markEnv.mode !== 'plan') {
        const named = (markEnv.plan_id ? (m.plans.get(markEnv.plan_id) ?? []) : (markEnv.ops ?? [])).some((op) => {
          const q = (op.fields as Record<string, string> | undefined)?.quote ?? m.list.find((x) => x.id === op.id)?.quote ?? '';
          return q !== '' && m.fail.includes(q);
        });
        if (named) {
          m.failed += 1;
          return json(route, 500, { error: 'internal' });
        }
        if (markEnv.plan_id && m.expire > 0) {
          m.expire -= 1;
          m.plans.delete(markEnv.plan_id);
          return json(route, 410, { error: 'plan_expired' });
        }
      }
      let out: Record<string, unknown>;
      if (markEnv.mode === 'plan') {
        const id = `plan-mark-${m.plans.size + 1}`;
        m.plans.set(id, markEnv.ops ?? []);
        out = { plan_id: id, preview: [] };
      } else {
        const ops = markEnv.plan_id ? (m.plans.get(markEnv.plan_id) ?? []) : (markEnv.ops ?? []);
        const created: string[] = [];
        for (const op of ops) {
          if (op.op === 'create') {
            const f = op.fields as Record<string, string>;
            if (!f.target || !f.style || (!['page_note', 'star'].includes(f.style) && !f.quote) || (['note', 'page_note'].includes(f.style) && !f.note)) return json(route, 422, { error: 'invalid' });
            m.n += 1;
            m.list.push({ id: `MK-${m.n}`, v: 'v:1', quote: null, before: null, after: null, section: null, note: null, ...f, created_ms: 1_800_000_000_000 + m.n, updated_ms: 1_800_000_000_000 + m.n } as MockMark);
            created.push(`MK-${m.n}`);
          } else {
            const row = m.list.find((x) => x.id === op.id);
            if (!row) return json(route, 404, { error: 'not_found' });
            if (row.v !== op.expected_version) return json(route, 409, { error: 'conflict' });
            if (op.op === 'void') m.list = m.list.filter((x) => x !== row);
            else {
              Object.assign(row, op.set ?? {});
              for (const k of (op.unset as string[] | undefined) ?? []) (row as unknown as Record<string, unknown>)[k] = null;
              row.v = `v:${Number(row.v.slice(2)) + 1}`;
            }
          }
          m.writes.push(op);
        }
        out = created.length > 0 ? { created } : { receipt: 'r-mark' };
      }
      m.keys.set(key, out);
      return answer(200, out);
    }

    if (req.method() === 'GET' && path.startsWith('/gem/')) {
      if (await deny()) return;
      if (path === '/gem/search') {
        // the real one is crates/flynnos-mcp/src/gem_search.rs
        if (state.gemSearchFails) return json(route, 503, { error: 'unavailable' });
        const q = (new URL(req.url()).searchParams.get('q') ?? '').toLowerCase();
        const pages = state.gem.flatMap((g) => {
          if (`${g.id} ${g.summary}`.toLowerCase().includes(q)) return [{ kind: g.kind, slug: g.slug, rank: 1 }];
          const line = g.part_of || g.stub ? undefined : g.body.split('\n').find((l) => l.toLowerCase().includes(q));
          return line ? [{ kind: g.kind, slug: g.slug, rank: 2, line: line.replace(/\[([^\]]*)\]\([^)]*\)/g, '$1').replace(/[*`#]/g, '').trim() }] : [];
        });
        return json(route, 200, { count: pages.length, pages });
      }
      const [kind, slug] = path.slice('/gem/'.length).split('/');
      const found = state.gem.find((g) => g.kind === kind && g.slug === slug);
      return found ? json(route, 200, { ...found, truncated: false }) : json(route, 404, { error: 'not_found' });
    }

    // the physical OK page (Portal stage 11)
    const act = /^\/approvals\/([^/]+)\/(open|approve|deny)$/.exec(path);
    if (path === '/approvals' && req.method() === 'GET') {
      if (await deny()) return;
      const r = state.approvals.record;
      return json(route, 200, {
        pending: r ? [{ id: r.id, summary: r.summary, agent: r.agent, model: r.model, state: r.state, created_ms: r.created_ms, expires_ms: r.expires_ms }] : [],
        device: { bound: true, this_device: state.approvals.thisDevice },
      });
    }
    if (act && req.method() === 'POST') {
      if (await deny()) return;
      const a = state.approvals;
      const [, id, what] = act;
      if (!a.thisDevice) return json(route, 403, { error: 'not_approval_device' });
      if (!a.record || a.record.id !== id) return json(route, 404, { error: 'not_found' });
      if (what === 'open') {
        if (a.record.state !== 'pending' && a.record.state !== 'opened') {
          return json(route, 409, { error: 'wrong_state', state: a.record.state });
        }
        a.record.state = 'opened';
        a.challenge = {
          approve: b64(`synthetic-approve-${id}-0123456789abcdef`),
          deny: b64(`synthetic-deny-${id}-0123456789abcdef`),
        };
        const opts = (challenge: string) => ({
          challenge_id: id,
          publicKey: {
            challenge,
            rpId: RP_ID,
            timeout: 120_000,
            userVerification: 'required',
            allowCredentials: a.allow.map((c) => ({ type: 'public-key', id: c })),
          },
        });
        return json(route, 200, { ok: true, approval: a.record, approve: opts(a.challenge.approve), deny: opts(a.challenge.deny) });
      }
      // approve or deny: the answer must be over that decision's own challenge
      const x = (body as unknown as { assertion?: Record<string, string> }).assertion ?? {};
      let why = '';
      if (a.record.state !== 'opened') why = 'wrong_state';
      else if (x.challenge_id !== id) why = 'bad_request';
      else {
        const cd = clientData(x.client_data_json ?? '');
        const want = what === 'approve' ? a.challenge?.approve : a.challenge?.deny;
        if (cd.type !== 'webauthn.get') why = 'wrong_type';
        else if (cd.challenge !== want) why = 'wrong_challenge';
        else if (!cd.origin.startsWith('http://localhost')) why = 'wrong_origin';
        else if (!x.signature || !x.authenticator_data || !x.credential_id) why = 'no_signature';
      }
      a.decided.push({ which: what ?? '', ok: why === '', why });
      if (why === 'wrong_state') return json(route, 409, { error: 'wrong_state', state: a.record.state });
      if (why) return json(route, 401, { error: 'failed' });
      a.record.state = what === 'approve' ? 'approved' : 'denied';
      const done = a.record.state;
      a.record = null;
      return json(route, 200, { ok: true, state: done, usable_until_ms: what === 'approve' ? 1_760_000_300_000 : null });
    }

    switch (`${req.method()} ${path}`) {
      case 'GET /registry':
        if (await deny()) return;
        return json(route, state.registryStatus, state.registry);
      case 'GET /smart':
        if (await deny()) return;
        if (state.smartFail) return json(route, state.smartFail, { error: 'unavailable' });
        return json(route, 200, { filters: state.smart.filters });
      case 'POST /command': {
        if (await deny()) return;
        const env = body as unknown as { mode: string; ops?: Record<string, unknown>[]; plan_id?: string; reason?: string; idempotency_key?: string };
        state.commands.push(env as Record<string, unknown>);
        // the ticket page (FT-542) pins to the item page's answer; every other screen to the index row
        const fromPage = (env.reason ?? '').endsWith('on the ticket page');
        if (env.mode === 'plan') {
          if (state.planRefuse) return json(route, state.planRefuse.status, { error: state.planRefuse.error, problems: (state.planRefuse.problems ?? []).map((message) => ({ message })) });
          const ops = env.ops ?? [];
          const preview: unknown[] = [];
          const warnings: unknown[] = [];
          /** The status each item is left in by the ops so far. */
          const left = new Map<unknown, string>();
          const handles = new Set(ops.filter((op) => op.op === 'create' && op.as).map((op) => op.as));
          for (const [i, op] of ops.entries()) {
            if (isCategoryOp(op)) {
              // a top-level category is the owner's (TK-010, TK-014): this route never runs one
              const area = op.op !== 'update' && !String(op.code).includes('.');
              const why = area ? 'Only the owner adds a top-level category' : categoryOp(state, op, true);
              if (why) return json(route, 422, { error: area ? 'not_permitted' : 'illegal_state', problems: [{ message: why }] });
              const have = state.categories?.find((c) => c.id === op.id)?.v;
              if (op.op === 'update' && op.expected_version !== have) return json(route, 409, { error: 'conflict', problems: [] });
              preview.push({ i, op: op.op });
              continue;
            }
            if (op.op === 'undo') {
              preview.push({ i, op: 'undo', receipt: op.receipt });
              continue;
            }
            if (op.op === 'create') {
              const fields = (op.fields ?? {}) as Record<string, unknown>;
              // a note has a body, not a subject (FT-863)
              const head = op.kind === 'note' ? fields.body : fields.subject;
              if (typeof head !== 'string' || !head) return json(route, 422, { error: 'invalid_argument', problems: [] });
              // the server's tag rule (crates/flynnos-items/src/schema.rs is_slug)
              if (((fields.tags ?? []) as string[]).some((t) => !/^[a-z0-9][a-z0-9-]{0,39}$/.test(t))) {
                return json(route, 422, { error: 'invalid_argument', problems: [{ path: `/ops/${i}/fields/tags`, code: 'invalid_argument', message: 'tags must be a list of slugs' }] });
              }
              preview.push({ i, op: 'create', kind: op.kind });
              continue;
            }
            // links carry no version, so neither op is pinned (FT-676)
            if (op.op === 'attach' || op.op === 'detach') {
              const known = op.op === 'attach' ? detailOf(state, op.id) && state.uploads.has(String(op.blob).replace('blob:sha256:', '')) : holderOf(state, op.link);
              if (!known) return json(route, 404, { error: 'not_found' });
              preview.push({ i, op: op.op });
              continue;
            }
            if (op.op === 'link' || op.op === 'unlink' || op.op === 'move') {
              const r = planLink(state, op, i, handles);
              if ('refuse' in r) return json(route, ...r.refuse);
              preview.push(r.row);
              if (r.warn) warnings.push({ path: `/ops/${i}`, code: 'no_change', message: r.warn });
              continue;
            }
            // a Codex rollback (C6) is pinned to the item page's answer; the server's floor refuses past Flynn's edit
            if (op.op === 'rollback_article') {
              const page = detailOf(state, op.id) as { v?: string; article?: { rollback_floor?: number | null } } | undefined;
              if (!page) return json(route, 404, { error: 'not_found' });
              if (op.expected_version !== page.v) return json(route, 409, { error: 'conflict', problems: [] });
              const floor = page.article?.rollback_floor;
              if (typeof floor !== 'number' || Number(op.to) < floor) {
                return json(route, 422, { error: 'not_permitted', problems: [{ message: `version ${floor} is Flynn's own edit and a rollback never undoes his words` }] });
              }
              preview.push({ i, op: 'update', id: op.id, changes: [] });
              continue;
            }
            const it = state.items.find((x) => x.id === op.id);
            const d = fromPage ? detailOf(state, op.id) : undefined;
            const have = fromPage ? d?.v : it?.v;
            if (have === undefined) return json(route, 404, { error: 'not_found' });
            if (op.expected_version !== have) return json(route, 409, { error: 'conflict', problems: [] });
            if (op.op === 'close' || op.op === 'reopen') {
              // as the server says it: the status change apart, from what an earlier op of the plan left
              const from = left.get(op.id) ?? it?.status;
              const to = (op.status as string | undefined) ?? (op.op === 'reopen' ? 'open' : 'done');
              left.set(op.id, to);
              preview.push({ i, op: op.op, id: op.id, ...(from && from !== to ? { status: { from, to } } : {}) });
              continue;
            }
            const set = (op.set ?? {}) as Record<string, unknown>;
            // a kind change the server cannot make: children only an epic can hold (its words, as it says them)
            const kid = d?.children?.[0];
            if (typeof set.kind === 'string' && set.kind !== 'epic' && kid) {
              return json(route, 422, {
                error: 'invalid_argument',
                message: '1 problem(s); nothing was written',
                problems: [{ path: `/ops/${i}/set/kind`, code: 'invalid_argument', message: `child ${kid.id} is a ${kid.kind}, which cannot sit under a ${set.kind}; move it first` }],
              });
            }
            preview.push({
              i,
              op: 'update',
              id: op.id,
              changes: [
                ...Object.entries(set).map(([field, to]) => ({ field, from: (it as unknown as Record<string, unknown> | undefined)?.[field] ?? null, to })),
                ...((op.unset ?? []) as string[]).map((field) => ({ field, from: null, to: null })),
              ],
            });
          }
          planNo += 1;
          const id = `pl-${planNo}`;
          state.plans.set(id, ops);
          if (fromPage) pagePlans.add(id);
          return json(route, 200, { ok: true, plan_id: id, expires_in_s: 900, digest: 'd', counts: { update: ops.length }, preview, warnings });
        }
        // an apply with no plan: comments only (append-only, never versioned), as the server takes them
        const inline = env.ops ?? [];
        if (!env.plan_id && inline.length > 0 && inline.every((op) => op.op === 'comment')) {
          for (const op of inline) {
            const d = detailOf(state, op.id);
            if (!d) return json(route, 404, { error: 'not_found' });
            const list = (d.comments ??= []);
            list.push({ no: list.length + 1, t: T0 + 7_200_000 + list.length * 60_000, by: 'flynn', prov: 'flynn', body: String(op.body) });
          }
          return json(route, 200, { ok: true, applied: inline.length, created: [], warnings: [], receipt: `rc-${state.receipts.size + 1}` });
        }
        // the key first, then the plan (crates/flynnos-tron/src/interim.rs apply)
        const key = env.idempotency_key ?? '';
        const had = applied.get(key);
        if (had && had.plan !== env.plan_id) return json(route, 409, { error: 'idempotency_key_reused', message: 'that key was used for a different request; nothing was written', problems: [] });
        if (had) return json(route, 200, { ok: true, replayed: true, receipt: had.receipt, created: had.created });
        const ops = state.plans.get(env.plan_id ?? '');
        if (!ops) return json(route, 404, { error: 'plan_not_found', message: 'the plan was lost, or is not yours; plan again', problems: [] });
        // single use
        state.plans.delete(env.plan_id ?? '');
        const rc = `rc-${state.receipts.size + 1}`;
        const was: { id: string; field: string; was: unknown }[] = [];
        const created: string[] = [];
        /** The items this plan made, by their handle. */
        const made = new Map<unknown, string>();
        for (const op of ops) {
          if (isCategoryOp(op)) {
            categoryOp(state, op, false);
            continue;
          }
          if (op.op === 'create') {
            const fields = (op.fields ?? {}) as Record<string, string>;
            const top = Math.max(0, ...state.items.filter((x) => x.id.startsWith('FT-')).map((x) => Number(x.id.slice(3)) || 0));
            const id = `FT-${top + 1}`;
            state.head += 1;
            state.items.push({
              id,
              kind: String(op.kind ?? 'task'),
              title: fields.subject ?? '',
              status: fields.status ?? 'open',
              tags: [],
              parent: op.parent as string | undefined,
              updated: Date.now(),
              v: 'v:1',
              seq: state.head,
              category: fields.category,
              priority: fields.priority,
            });
            // the new ticket has a page of its own
            state.detail[id] ??= {
              id,
              kind: String(op.kind ?? 'task'),
              v: 'v:1',
              title: fields.subject ?? '',
              created: T0,
              updated: T0,
              closed: null,
              provenance: { by: 'flynn', prov: 'flynn' },
              fields: [{ name: 'subject', type: 'text', value: fields.subject ?? '', prov: 'flynn' }],
              parent: null,
              children: [],
              links: [],
              attachments: [],
              history: [],
            };
            created.push(id);
            if (op.as) made.set(op.as, id);
            continue;
          }
          if (op.op === 'rollback_article') {
            // a new version that reads like the old one, written by the person on the Portal
            const d = detailOf(state, op.id) as unknown as { v: string; article: { current: number; versions: unknown[] } };
            const n = d.article.current + 1;
            d.v = `v:${n}`;
            d.article = { ...d.article, current: n, versions: [{ v: n, t: T0 + 9_000_000, by: 'flynn', prov: 'flynn', what: 'changed', fields: ['body'] }, ...d.article.versions] };
            continue;
          }
          if (op.op === 'attach') {
            const d = detailOf(state, op.id)!;
            const hash = String(op.blob).replace('blob:sha256:', '');
            const filename = String(op.filename);
            linkNo += 1;
            (d.attachments ??= []).push({
              link: `LK-${linkNo}`,
              hash,
              filename,
              caption: null,
              size: state.uploads.get(hash)?.text.length ?? 0,
              mime: 'text/plain',
              // markup is never shown, whatever its bytes look like
              inline: !/\.(html?|svg|xml|js)$/i.test(filename),
            });
            continue;
          }
          if (op.op === 'detach') {
            const d = holderOf(state, op.link);
            if (d) d.attachments = d.attachments?.filter((a) => a.link !== op.link);
            continue;
          }
          if (op.op === 'link' || op.op === 'unlink' || op.op === 'move') {
            linkNo += 1;
            applyLink(state, { ...op, to: made.get(op.to) ?? op.to }, `LK-${linkNo}`);
            const it = op.op === 'move' ? state.items.find((x) => x.id === op.id) : undefined;
            if (it) {
              it.parent = (op.parent as string | null) ?? undefined;
              it.v = `v:${Number(it.v.slice(2)) + 1}`;
              state.head += 1;
              it.seq = state.head;
            }
            continue;
          }
          if (op.op === 'undo') {
            for (const w of state.receipts.get(op.receipt as string) ?? []) {
              const it = state.items.find((x) => x.id === w.id);
              if (it) (it as unknown as Record<string, unknown>)[w.field] = w.was;
              if (it) {
                state.head += 1;
                it.seq = state.head;
              }
            }
            continue;
          }
          const d = pagePlans.has(env.plan_id ?? '') ? detailOf(state, op.id) : undefined;
          if (d) applyToDetail(d, op, state.registry);
          const it = state.items.find((x) => x.id === op.id);
          if (!it) continue;
          // a close or a reopen names the status it lands in
          const moved = (op.op === 'close' || op.op === 'reopen') && op.status ? { status: String(op.status) } : {};
          for (const [field, to] of Object.entries({ ...((op.set ?? {}) as Record<string, string>), ...moved })) {
            was.push({ id: it.id, field, was: (it as unknown as Record<string, unknown>)[field] });
            (it as unknown as Record<string, unknown>)[field] = to;
          }
          state.head += 1;
          it.seq = state.head;
          touchBlocked(state, it.id);
          it.v = `v:${Number(it.v.slice(2)) + 1}`;
        }
        state.receipts.set(rc, was);
        if (key) applied.set(key, { plan: env.plan_id ?? '', receipt: rc, created });
        if (ops.some((op) => state.loseAnswer.delete(String(op.op)))) return state.loseAnswerAs ? route.fulfill({ status: state.loseAnswerAs, contentType: 'text/html', body: 'bad gateway' }) : route.abort();
        return json(route, 200, { ok: true, applied: ops.length, created, warnings: [], receipt: rc });
      }
      case 'GET /tiles':
        if (await deny()) return;
        return json(route, state.tilesStatus, state.tiles);
      case 'GET /gem':
        if (await deny()) return;
        return json(route, 200, {
          count: state.gem.length,
          pages: state.gem.map((g) => ({ kind: g.kind, slug: g.slug, id: g.id, summary: g.summary, stub: g.stub, part_of: g.part_of })),
        });
      case 'GET /work':
        if (await deny()) return;
        if (state.work.fail) return json(route, 500, { error: 'internal' });
        return json(route, 200, state.work.body);
      case 'GET /status-updates':
        // none yet; changes.spec.ts answers with its own
        if (await deny()) return;
        return json(route, 200, { now_ms: T0, total: 0, updates: [], next: null });
      case 'GET /categories': {
        if (await deny()) return;
        if (!state.categories) return json(route, 404, { error: 'not_found' });
        // hidden: archived, or under an area that is, or that has no record
        const live = new Set(state.categories.filter((c) => !c.archived).map((c) => c.code));
        return json(route, 200, {
          unsorted_open: 4,
          categories: state.categories.map(({ archived, ...c }) => ({ ...c, hidden: archived === true || !live.has(c.code.split('.')[0]!) })),
        });
      }
      // the stored files on no item (FT-1554)
      case 'GET /owner/files': {
        if (await deny()) return;
        return state.loose ? json(route, 200, state.loose) : json(route, 500, { error: 'internal' });
      }
      // one stored file, before it is forgotten (FT-1554)
      case 'POST /owner/file': {
        if (await deny()) return;
        const blob = String(body.blob);
        const f = state.storedFiles[blob.replace('blob:sha256:', '')];
        return f ? json(route, 200, { blob, ...f }) : json(route, 404, { error: 'not_found' });
      }
      // the owner step-up: one op, a plan and a passkey request bound to it
      case 'POST /owner/begin': {
        if (await deny()) return;
        const env = body as unknown as { mode: string; ops: Record<string, unknown>[] };
        const op = env.ops[0]!;
        if (op.op === 'confirm' || op.op === 'void') {
          // FT-483: proposed rules and procedures, each at the version that was shown
          if (env.ops.some((o) => detailOf(state, o.id)?.v !== o.expected_version)) return json(route, 409, { error: 'conflict' });
          const id = `pl-own-${state.ownerPlans.size + 1}`;
          state.ownerPlans.set(id, { op: 'proposals', list: env.ops });
          return json(route, 200, { ok: true, plan_id: id, action: 'a'.repeat(64), preview: env.ops.map((o) => ({ op: o.op, id: o.id })), step_up: requestOptions() });
        }
        if (op.op === 'retire') {
          // FT-483: a live rule at the version that was shown
          const d = detailOf(state, op.id) as { retire?: { v: string } } | undefined;
          if (d?.retire?.v !== op.expected_version) return json(route, 409, { error: 'conflict' });
          const id = `pl-own-${state.ownerPlans.size + 1}`;
          state.ownerPlans.set(id, op);
          return json(route, 200, { ok: true, plan_id: id, action: 'a'.repeat(64), preview: [{ op: 'update', id: op.id }], step_up: requestOptions() });
        }
        if (op.op === 'forget_files') {
          const id = `pl-own-${state.ownerPlans.size + 1}`;
          state.ownerPlans.set(id, op);
          const used = new Set((state.blockedAtPlan ?? []).map((h) => `blob:sha256:${h}`));
          const left = (op.blobs as string[]).filter((x) => used.has(x)).map((blob) => ({ blob, why: 'it is not on the list of files on nothing: something may use it now' }));
          return json(route, 200, { ok: true, plan_id: id, step_up: requestOptions(), count: (op.blobs as string[]).length - left.length, left });
        }
        if (op.op === 'forget_file') {
          const f = state.storedFiles[String(op.blob).replace('blob:sha256:', '')];
          if (!f) return json(route, 422, { error: 'not_found', problems: [{ message: 'no such stored file' }] });
          if (f.forgotten) return json(route, 422, { error: 'illegal_state', problems: [{ message: 'that file is already forgotten' }] });
          if (f.blockers.length) return json(route, 422, { error: 'illegal_state', problems: [{ message: `it cannot be forgotten: ${f.blockers.join('; ')}` }] });
          if (JSON.stringify(op.uses) !== JSON.stringify(f.uses)) return json(route, 409, { error: 'conflict' });
          const id = `pl-own-${state.ownerPlans.size + 1}`;
          state.ownerPlans.set(id, op);
          return json(route, 200, { ok: true, plan_id: id, step_up: requestOptions() });
        }
        if (op.op === 'accept_device') {
          // the plan of an accept: the waiting record, and the older one when it is set up again
          const devs = (state.devices as { devices: { id: string; state: string }[] }).devices;
          const waiting = devs.find((d) => d.id === op.id && d.state === 'waiting') as { v: string } | undefined;
          const older = op.replaces === undefined ? undefined : devs.find((d) => d.id === op.replaces && d.state === 'ready');
          if (!waiting || (op.replaces !== undefined && !older)) return json(route, 404, { error: 'not_found' });
          // only what was shown: another version is a conflict, nothing planned
          if (op.expected_version !== waiting.v || (older && op.replaces_version !== (older as unknown as { v: string }).v)) return json(route, 409, { error: 'conflict' });
          const preview = older ? [{ op: 'update', id: older.id }, { op: 'void', id: waiting.id }] : [{ op: 'update', id: waiting.id }];
          const id = `pl-own-${state.ownerPlans.size + 1}`;
          state.ownerPlans.set(id, op);
          return json(route, 200, { ok: true, plan_id: id, action: 'a'.repeat(64), preview, step_up: requestOptions() });
        }
        if (op.op === 'answer') {
          // FT-1262, FT-1940: a question that is open or asked, an answer that is not blank, the version that was shown
          const d = detailOf(state, op.id);
          const status = d?.fields.find((f) => f.name === 'status')?.value;
          // the server looks at the version first: a changed question is a conflict
          if (d && op.expected_version !== d.v) return json(route, 409, { error: 'conflict' });
          if (!d || d.kind !== 'question' || d.closed || (status !== 'open' && status !== 'asked')) return json(route, 422, { error: 'not_permitted', problems: [{ message: 'not a question that waits for an answer' }] });
          if (!String(op.answer).trim()) return json(route, 422, { error: 'not_permitted', problems: [{ message: 'an answer cannot be blank' }] });
          const id = `pl-own-${state.ownerPlans.size + 1}`;
          state.ownerPlans.set(id, op);
          return json(route, 200, { ok: true, plan_id: id, action: 'a'.repeat(64), preview: [{ op: 'answer', id: op.id }], step_up: requestOptions() });
        }
        if (op.op === 'update' && typeof (op.set as { pinned?: unknown } | undefined)?.pinned === 'boolean') {
          // FT-1557: pin or unpin an article, at the version that was shown
          const d = state.detail[String(op.id)] as { v: string } | undefined;
          if (!d) return json(route, 404, { error: 'not_found' });
          if (op.expected_version !== d.v) return json(route, 409, { error: 'conflict' });
          const id = `pl-own-${state.ownerPlans.size + 1}`;
          state.ownerPlans.set(id, op);
          return json(route, 200, { ok: true, plan_id: id, action: 'a'.repeat(64), preview: [{ op: 'update', id: op.id }], step_up: requestOptions() });
        }
        if (env.mode !== 'plan' || env.ops.length !== 1 || !isCategoryOp(op) || op.op === 'update' || String(op.code).includes('.')) {
          return json(route, 422, { error: 'not_permitted', problems: [{ message: 'a passkey step-up may not run this' }] });
        }
        const why = categoryOp(state, op, true);
        if (why) return json(route, 422, { error: 'illegal_state', problems: [{ message: why }] });
        // what the plan changes: the area, and for a hide its live sub-categories
        const rows = (state.categories ?? [])
          .filter((c) => c.code === op.code || (op.op === 'archive_category' && !c.archived && c.code.startsWith(`${String(op.code)}.`)))
          .map((c) => ({ i: 0, op: 'update', id: c.id, from_version: c.v }));
        // an op on several items starts with a summary row, as the planner's does (bulk_rows in crates/flynnos-items/src/plan.rs)
        const bulk = { op: 'bulk', at: '/ops/0', via: 'targets', count: rows.length, targets: Object.fromEntries(rows.map((r) => [r.id, r.from_version])) };
        const preview = rows.length > 1 ? [bulk, ...rows] : rows;
        const id = `pl-own-${state.ownerPlans.size + 1}`;
        state.ownerPlans.set(id, op);
        return json(route, 200, { ok: true, plan_id: id, action: 'a'.repeat(64), preview, step_up: requestOptions() });
      }
      case 'POST /owner/finish': {
        if (await deny()) return;
        const b = body as unknown as { plan_id: string; assertion: Record<string, string> };
        const op = state.ownerPlans.get(b.plan_id);
        if (!op) return json(route, 404, { error: 'plan_not_found' });
        if (checkAnswer(b.assertion, 'webauthn.get')) return json(route, 401, { error: 'failed' });
        state.ownerPlans.delete(b.plan_id);
        if (op.op === 'proposals') {
          const list = op.list as Record<string, unknown>[];
          const done = new Set(list.map((o) => String(o.id)));
          for (const id of done) delete (detailOf(state, id) as { proposal?: unknown }).proposal;
          const waiting = state.home.digest.proposals as { total: number; rules: { id: string }[] } | undefined;
          if (waiting) {
            const rules = waiting.rules.filter((r) => !done.has(r.id));
            state.home.digest = { ...state.home.digest, proposals: rules.length ? { ...waiting, total: rules.length, rules } : undefined };
          }
          state.ownerApplied.push(...list);
          return json(route, 200, { ok: true, applied: list.length, receipt: 'rc-own-1' });
        }
        if (op.op === 'retire') {
          delete (detailOf(state, op.id) as { retire?: unknown }).retire;
          state.ownerApplied.push(op);
          return json(route, 200, { ok: true, applied: 1, receipt: 'rc-own-1' });
        }
        if (op.op === 'forget_files') {
          // what is on the list still and not in use goes; the rest is named
          const listed = new Set(state.loose?.files.map((f) => f.blob));
          const used = new Set((state.comesIntoUse ?? []).map((h) => `blob:sha256:${h}`));
          const asked = op.blobs as string[];
          const forgotten = asked.filter((x) => listed.has(x) && !used.has(x));
          const left = asked.filter((x) => !forgotten.includes(x)).map((blob) => ({ blob, why: 'it is not on the list of files on nothing: something may use it now' }));
          for (const x of forgotten) forgetStored(state, x.replace('blob:sha256:', ''));
          state.ownerApplied.push(op);
          return json(route, 200, { ok: true, applied: forgotten.length, forgotten, left, purge_incomplete: false });
        }
        if (op.op === 'forget_file') {
          const hex = String(op.blob).replace('blob:sha256:', '');
          const f = state.storedFiles[hex]!;
          if (JSON.stringify(op.uses) !== JSON.stringify(f.uses)) return json(route, 409, { error: 'conflict' });
          forgetStored(state, hex);
          state.ownerApplied.push(op);
          if (state.loseAnswer.delete('forget_file')) return route.abort();
          return json(route, 200, { ok: true, applied: 1, purge_incomplete: state.purgeIncomplete === true });
        }
        if (op.op === 'accept_device') {
          const body = state.devices as { devices: Record<string, unknown>[] };
          const at = body.devices.findIndex((d) => d.id === op.id);
          const w = body.devices[at] as { says_about_itself: { name: string; reach: string; screen_pin: string; ha_entity: string; addresses: string[] } };
          if (op.replaces === undefined) {
            body.devices[at] = { id: op.id, v: 'v:2', host_key_fingerprints: [], state: 'ready', name: w.says_about_itself.name, job: '', system: '', notes: '', addresses: [...w.says_about_itself.addresses], port: 22, login: 'claude', tags: [], up: null, checked_ms: null, last_used_ms: null, jobs: [], reach: w.says_about_itself.reach, screen_pin: w.says_about_itself.screen_pin, ha_entity: w.says_about_itself.ha_entity };
          } else {
            body.devices.splice(at, 1);
          }
        } else if (op.op === 'answer') {
          // the answer, the status and the close, as the planner writes them
          const d = detailOf(state, op.id)!;
          d.fields = d.fields.filter((f) => f.name !== 'answer' && f.name !== 'status' && f.name !== 'waiting_on');
          d.fields.push({ name: 'status', type: 'enum', value: 'answered', prov: 'flynn' }, { name: 'answer', type: 'text', value: op.answer, prov: 'flynn' });
          d.closed = { t: T0 + 7_200_000, by: 'flynn' };
          d.v = `v:${Number(d.v.slice(2)) + 1}`;
        } else if (op.op === 'update' && (op.set as { pinned?: boolean } | undefined)?.pinned !== undefined) {
          const d = state.detail[String(op.id)] as { v: string; article: { pinned: boolean; current: number } };
          d.article.pinned = (op.set as { pinned: boolean }).pinned;
          d.article.current += 1;
          d.v = `v:${d.article.current}`;
        } else categoryOp(state, op, false);
        state.ownerApplied.push(op);
        if (state.loseAnswer.delete(String(op.op))) return route.abort();
        return json(route, 200, { ok: true, applied: 1, receipt: 'rc-own-1' });
      }
      case 'GET /devices':
        if (await deny()) return;
        return json(route, state.devicesStatus, state.devices);
      case 'GET /loops':
        if (await deny()) return;
        return json(route, state.loopsStatus, state.loops);
      case 'GET /github':
        if (await deny()) return;
        return json(route, state.githubStatus, state.github);
      case 'GET /auth/security':
        if (await deny()) return;
        return json(route, 200, { passkeys: state.passkeys, sessions: state.sessions, tokens: state.tokens, time_zone: state.timeZone });
      case 'POST /auth/signin/begin':
        return json(route, 200, requestOptions());
      case 'POST /auth/signin/finish': {
        const bad = checkAnswer(body, 'webauthn.get');
        if (bad || !body.credential_id || !body.signature || !body.authenticator_data) return json(route, 401, { error: 'failed' });
        state.signedIn = true;
        return json(route, 200, { ok: true, session_id: 'se-1', passkey_id: 'pk-1' });
      }
      case 'POST /auth/enrol/begin':
        if (body.link !== LINK) return json(route, 400, { error: 'bad_link' });
        return json(route, 200, creationOptions());
      case 'POST /auth/enrol/finish': {
        const bad = checkAnswer(body, 'webauthn.create');
        if (body.link !== LINK || bad || !body.attestation_object) return json(route, 400, { error: 'failed' });
        state.signedIn = true;
        state.passkeys = [
          { id: 'pk-new', label: body.label ?? '', alg: 'ES256', created: T0, last_used: null, backup_eligible: true },
          ...state.passkeys,
        ];
        return json(route, 200, { ok: true, session_id: 'se-1', passkey_id: 'pk-new' });
      }
      case 'POST /auth/reauth/begin':
        if (await deny()) return;
        return json(route, 200, requestOptions());
      case 'POST /auth/reauth/finish': {
        const denied = await deny();
        if (denied) return;
        if (checkAnswer(body, 'webauthn.get')) return json(route, 401, { error: 'failed' });
        state.fresh = true;
        return json(route, 200, { ok: true, fresh_for_s: 120 });
      }
      case 'POST /auth/passkeys/add/begin':
        if (await deny()) return;
        if (!state.fresh) return json(route, 403, { error: 'reauth_required' });
        return json(route, 200, creationOptions());
      case 'POST /auth/passkeys/add/finish': {
        if (await deny()) return;
        if (!state.fresh) return json(route, 403, { error: 'reauth_required' });
        if (checkAnswer(body, 'webauthn.create') || !body.attestation_object) return json(route, 400, { error: 'failed' });
        state.fresh = false;
        state.passkeys = [...state.passkeys, { id: 'pk-added', label: body.label ?? '', alg: 'ES256', created: T0 + 5000, last_used: null, backup_eligible: true }];
        return json(route, 200, { ok: true, passkey_id: 'pk-added' });
      }
      case 'POST /auth/passkeys/revoke':
      case 'POST /auth/tokens/revoke': {
        if (await deny()) return;
        if (!state.fresh) return json(route, 403, { error: 'reauth_required' });
        state.fresh = false;
        if (path.includes('tokens')) {
          if (!state.tokens.some((t) => t.id === body.id)) return json(route, 404, { error: 'not_found' });
          state.tokens = state.tokens.filter((t) => t.id !== body.id);
        } else {
          if (!state.passkeys.some((p) => p.id === body.id)) return json(route, 404, { error: 'not_found' });
          if (state.passkeys.length <= 1) return json(route, 409, { error: 'last_passkey' });
          state.passkeys = state.passkeys.filter((p) => p.id !== body.id);
        }
        return json(route, 200, { ok: true });
      }
      case 'POST /auth/sessions/revoke':
        if (await deny()) return;
        if (!state.sessions.some((s) => s.id === body.id)) return json(route, 404, { error: 'not_found' });
        state.sessions = state.sessions.filter((s) => s.id !== body.id);
        return json(route, 200, { ok: true });
      case 'GET /index': {
        // who was signed in when the request arrived decides the answer, even
        // if the gate holds it past a sign-out (a stale answer)
        const allowed = state.signedIn;
        const q = new URL(req.url()).searchParams;
        if (state.indexGate) await state.indexGate;
        if (q.get('after') !== null && state.laterPageGate) await state.laterPageGate;
        if (!allowed) return json(route, 401, { error: 'sign_in_required' });
        const since = q.get('since');
        const delta = since !== null && q.get('epoch') === state.epoch && Number(since) <= state.head;
        const reset = since !== null && !delta;
        // order key n: the position in the item list, 1 based
        const after = Number(q.get('after') ?? 0);
        const all = state.items
          .map((i, k) => ({ i, n: k + 1 }))
          .filter(({ i, n }) => n > after && (delta ? i.seq > Number(since) : !i.gone));
        const size = state.pageSize > 0 ? state.pageSize : all.length;
        const part = all.slice(0, size);
        const blockedBy = (i: MockItem) => i.blocked_by ?? blockersOf(state, i.id).map((b) => b.id);
        // a blocked ticket that needs nobody is in the server's blocked_waiting lane
        const laneOf = (i: MockItem) => (i.lane && blockedBy(i).length > 0 && !['needs_flynn', 'done'].includes(i.lane) ? 'blocked_waiting' : i.lane);
        const rows = part.map(({ i }) =>
          i.gone
            ? { id: i.id, gone: true }
            : {
                id: i.id,
                kind: i.kind,
                title: i.title,
                status: i.status,
                tags: i.tags,
                updated: i.updated,
                v: i.v,
                category: i.category,
                priority: i.priority,
                parent: i.parent,
                category_label: i.category_label,
                area_label: i.area_label,
                lane: laneOf(i),
                needs_you: i.needs_you,
                due: i.due,
                start: i.start,
                planned: i.planned,
                // left out when none, as the server does
                blocked_by: blockedBy(i).length > 0 ? blockedBy(i) : undefined,
                other_blockers: i.other_blockers,
                created_by: i.created_by,
              },
        );
        const next = all.length > size ? String(part[part.length - 1]!.n) : null;
        try {
          return await json(route, 200, { epoch: state.epoch, head: state.head, rows, next, reset });
        } catch {
          // the page gave up on this request (an aborted fetch): nothing to answer
          return;
        }
      }
      case 'POST /capture': {
        // the shape rules, statuses and replay answer of the real route
        // (find.rs, portal.rs); capture-contract.json holds both to them
        if (await deny()) return;
        const key = body.idempotency_key ?? '';
        const subject = body.subject ?? '';
        const as = typeof body.as === 'string' ? body.as : undefined;
        state.captureLog.push({ subject, key, ...(as ? { as } : {}) });
        const bad = captureProblem(body as unknown as Record<string, unknown>);
        const refused = state.captureRefuse.includes(subject) ? 'subject' : bad;
        if (refused) return json(route, 400, { error: 'bad_capture', message: 'synthetic refusal', kind: refused });
        if (state.captureConflict.includes(subject)) return json(route, 409, { error: 'idempotency_key_reused' });
        const sentAs = JSON.stringify([subject.trim(), as ?? null, body.body ?? null, body.tags ?? null]);
        const proof = { seq_last: 1, tree_size: 2, record_hash: 'f'.repeat(64), checkpoint: null };
        const had = state.captured.get(key);
        if (had) {
          // a key a test seeded has no first request to compare with
          if ((capturedAs.get(key) ?? sentAs) !== sentAs) return json(route, 409, { error: 'idempotency_key_reused' });
          return json(route, 200, { ok: true, replayed: true, receipt: 'rc-1', created: [had], proof });
        }
        // a quick note (FT-864) gets a note's id
        const id = as === 'note' ? `NT-${70 + state.captured.size}` : `FT-${900 + state.captured.size}`;
        state.captured.set(key, id);
        capturedAs.set(key, sentAs);
        return json(route, 200, { ok: true, applied: 1, created: [id], warnings: [], receipt: 'rc-1', proof });
      }
      case 'POST /handoff': {
        if (await deny()) return;
        const b = body as unknown as { about: string; note: string; idempotency_key: string };
        if (state.handoffMode === 'refused') return json(route, 422, { error: 'invalid_argument' });
        const had = state.handoffs.find((h) => h.key === b.idempotency_key);
        // a dropped connection: the write happened, the answer never arrived
        if (!had) state.handoffs.push({ key: b.idempotency_key, about: b.about, note: b.note });
        if (state.handoffMode === 'drop') return route.abort('connectionreset');
        return json(route, 200, had ? { ok: true, replayed: true, receipt: 'rc-1' } : { ok: true, applied: 1, created: ['FT-950'] });
      }
      case 'POST /auth/signout':
        if (await deny()) return;
        state.signedIn = false;
        return json(route, 200, { ok: true });
      case 'POST /auth/signout-everywhere':
        if (await deny()) return;
        state.signedIn = false;
        return json(route, 200, { ok: true, ended: state.sessions.length });
      case 'GET /home/digest':
      case 'GET /home/health':
      case 'POST /home/caught-up': {
        if (await deny()) return;
        if (state.home.gate) await state.home.gate;
        if (state.home.fail) return json(route, 500, { error: 'internal' });
        if (path === '/home/health') return json(route, 200, state.home.health);
        if (path === '/home/digest') {
          return json(route, 200, new URL(req.url()).searchParams.has('hours') ? state.home.lookBack : state.home.digest);
        }
        // caught up: the mark moves to the head the page sent; nothing is newer
        state.home.caughtUp.push(Number((body as unknown as { head: number }).head));
        state.home.digest = { ...state.home.digest, mode: 'mark', changed_total: 0, finished: [], groups: [], rolled: { readings: 0, checkpoints: 0 }, since: state.home.digest.head };
        return json(route, 200, { ok: true, since: state.home.digest.head, since_ms: 1_760_000_200_000 });
      }
      default:
        if (await deny()) return;
        return json(route, 404, { error: "not_found" });
    }
  });
  return state;
}

/** A virtual authenticator (Chromium only, over CDP): Face ID stand-in that always passes. */
export async function addVirtualAuthenticator(page: Page): Promise<() => Promise<string[]>> {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('WebAuthn.enable');
  const { authenticatorId } = await cdp.send('WebAuthn.addVirtualAuthenticator', {
    options: {
      protocol: 'ctap2',
      transport: 'internal',
      hasResidentKey: true,
      hasUserVerification: true,
      isUserVerified: true,
      automaticPresenceSimulation: true,
    },
  });
  // the ids of the credentials it holds, base64url (for an allow list)
  return async () => {
    const { credentials } = await cdp.send('WebAuthn.getCredentials', { authenticatorId });
    return credentials.map((c) => c.credentialId.replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, ''));
  };
}
