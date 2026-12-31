// The API's types, written by hand to match crates/flynnos-portal-api for now.
// Generating them from an OpenAPI document (utoipa) is deferred until the API
// has more than a few routes; until then a contract test keeps these true.

export const API_VERSION = 1;

/** GET /api/v1/health */
export interface HealthResponse {
  ok: boolean;
  api: number;
}

/** GET /api/v1/build */
export interface BuildResponse {
  api: number;
  /** The daemon's own version string. */
  server: string;
  /** The web build id now in place on the server, if it knows one. */
  web: string | null;
  /** True or false when both ids are known; null when it cannot say. */
  client_stale: boolean | null;
}

/** An error body: { "error": "sign_in_required" } and the like. */
export interface ApiError {
  error: string;
  message?: string;
}

/** The command envelope of POST /api/v1/command (sign-in required). */
export interface CommandEnvelope {
  v: 1;
  mode: 'plan' | 'apply';
  ops?: Record<string, unknown>[];
  plan_id?: string;
  idempotency_key: string;
  reason?: string;
}

/** `changed` on /events: something changed, refetch what you show. */
export interface ChangedNotice {
  kind: string;
  id: string;
  seq: number;
}

/** `resync` on /events: you missed too much, refetch everything you show. */
export interface ResyncNotice {
  seq: number;
}

/**
 * `show` on /events (FT-283): Claude put a Portal page on this device. Generic
 * on purpose ("open this route"), so other surfaces can follow later. Untrusted:
 * checked again by followAllowed and parseShow before anything moves.
 */
export interface ShowNotice {
  path: string;
  /** Plain text, at most 80 characters; may be empty. */
  label: string;
  /** Grows with each show; a tab acts on one seq once. */
  seq: number;
}

// ---- /api/v1/auth (crates/flynnos-portal-api, auth_routes.rs) ----
// Every byte string in these bodies is base64url, no padding. Times are
// milliseconds since 1970 (UTC).

/** A WebAuthn credential descriptor as the server sends it (JSON form). */
export interface CredentialDescriptorJSON {
  type: 'public-key';
  id: string;
}

/** POST signin/begin and reauth/begin. */
export interface RequestOptionsReply {
  challenge_id: string;
  publicKey: {
    challenge: string;
    rpId: string;
    timeout: number;
    userVerification: UserVerificationRequirement;
    /** Empty or absent: a discoverable credential is used. */
    allowCredentials?: CredentialDescriptorJSON[];
  };
}

/** POST enrol/begin and passkeys/add/begin. */
export interface CreationOptionsReply {
  challenge_id: string;
  publicKey: {
    rp: { id: string; name: string };
    user: { id: string; name: string; displayName: string };
    challenge: string;
    pubKeyCredParams: { type: 'public-key'; alg: number }[];
    timeout: number;
    attestation: AttestationConveyancePreference;
    authenticatorSelection: {
      residentKey: ResidentKeyRequirement;
      requireResidentKey: boolean;
      userVerification: UserVerificationRequirement;
    };
    excludeCredentials?: CredentialDescriptorJSON[];
  };
}

export interface PasskeyRow {
  id: string;
  label: string;
  alg: string;
  created: number;
  last_used: number | null;
  backup_eligible: boolean;
}

export interface SessionRow {
  id: string;
  passkey_label: string;
  created: number;
  last_seen: number;
  source: string;
  /** This is the session asking. */
  current: boolean;
}

/** An agent grant; the page calls it a token. */
export interface TokenRow {
  id: string;
  agent: string;
  client_id: string;
  label: string;
  scopes: string[];
  created: number;
  last_used: number;
  approved_by: string;
}

/** A token of the Chrome extension (F-064.5): short-lived, scoped. */
export interface ExtTokenRow {
  id: string;
  /** The extension's id (32 letters a to p). */
  client_id: string;
  scopes: string[];
  created: number;
  expires: number;
}

/** GET /api/v1/auth/security (200 when signed in, 401 when not). */
export interface SecurityPage {
  passkeys: PasskeyRow[];
  sessions: SessionRow[];
  tokens: TokenRow[];
  /** Absent from an older server. */
  extensions?: ExtTokenRow[];
}

/** POST ext/authorize/begin: the passkey options and what is being granted. */
export interface ExtAuthorizeReply extends RequestOptionsReply {
  client_id: string;
  scopes: string[];
}

/** The fields the extension puts in the authorize page's address. */
export interface ExtAuthorizeParams {
  client_id: string;
  redirect_uri: string;
  scope: string;
  state: string;
  code_challenge: string;
  code_challenge_method: string;
}

/** One allowlisted Home Assistant entity inside a tile. */
export interface TileEntity {
  id: string;
  label: string;
  /** `ok`: fresh value; `stale`: last value, link not alive; `unavailable`/`unknown`: no value. */
  status: 'ok' | 'stale' | 'unavailable' | 'unknown';
  /** Home Assistant's state text; null unless `ok` or `stale`. */
  state: string | null;
  unit: string | null;
  /** When Home Assistant last changed it (ms since the epoch), if known. */
  changed_ms: number | null;
}

export interface TileRow {
  id: string;
  label: string;
  /** `fresh`: link alive and a value; `stale`: grey, shows its age; `unknown`: no value. */
  state: 'fresh' | 'stale' | 'unknown';
  /** Seconds since Home Assistant was last heard, when stale. */
  age_s: number | null;
  entities: TileEntity[];
}

/** GET /api/v1/tiles (signed in). Values are outside data from Home Assistant. */
export interface TilesResponse {
  configured: boolean;
  source: 'home_assistant';
  provenance: 'outside';
  link: 'off' | 'connecting' | 'up' | 'stale' | 'down';
  now_ms: number;
  heard_ms: number | null;
  tiles: TileRow[];
}

// ---- /api/v1/home (crates/flynnos-portal-api, home.rs; data from flynnosd's portal_home.rs) ----

export type Outcome = 'shipped' | 'reported' | 'decided' | 'proposed' | 'opened' | 'stuck' | 'updated';

export interface DigestItem {
  id: string;
  /** Null when the kind has no plain title field. */
  title: string | null;
}

/** One line of a workstream: how many items had this outcome, and a few of them. */
export interface DigestLine {
  outcome: Outcome;
  count: number;
  items: DigestItem[];
}

export interface DigestGroup {
  /** The workstream: the item's category, else its kind. */
  name: string;
  total: number;
  lines: DigestLine[];
}

export interface NeedsRow {
  id: string;
  kind: string;
  title: string | null;
  /** The version to write against; an older server sends none, and the row then has no buttons. */
  v?: string;
  /** One line: what he has to do (the `waiting_on` note without its "owner"). */
  ask?: string;
  /** Since when it has waited. */
  since_ms?: number;
  /** A waiting ticket: the status to hand it back in. */
  back?: string;
  /** The day it was put off to, when one is stored. */
  start?: string;
  /** A question that waits for his answer, with its choices. */
  asked?: boolean;
  choices?: string[];
  /** The newest comment's number; a later one shows a cleared notice again. */
  comment_no?: number;
  /** The release that hands it to him, by claim number: a later one is a new ask. */
  wait_no?: number;
  /** Fewer buttons: 'later' has no Done (only a release hands it to him), 'open' only opens. */
  acts?: 'later' | 'open';
  /** He cleared its notice at this version: still waiting, just not listed. */
  cleared?: boolean;
}

/** One group of the Focus section: how many, and the newest few. */
export interface FocusGroup {
  total: number;
  rows: NeedsRow[];
}

export interface LoopRow {
  id: string;
  text: string;
}

/** GET /api/v1/home/digest */
export interface DigestResponse {
  /** Proposed rules and procedures waiting for his yes (FT-483). */
  proposals?: import('./proposal').Proposals;
  /** Where the window came from: the saved mark, a look-back, or nowhere. */
  mode: 'mark' | 'since' | 'hours' | 'none';
  /** The ledger position now; send it back to mark caught up. */
  head: number;
  /** The position the window starts at (null when mode is none). */
  since: number | null;
  /** When the window starts, ms since 1970 (null when the server cannot say). */
  since_ms: number | null;
  changed_total: number;
  /** Finished work (closed tickets, status updates, decisions), shown first. */
  finished: DigestGroup['lines'];
  /** The other changes, by workstream. */
  groups: DigestGroup[];
  /** Readings and checkpoints: only how many changed. */
  rolled: { readings: number; checkpoints: number };
  hidden_groups: number;
  needs_flynn: { total: number; rows: NeedsRow[] };
  /** The Focus groups; an older server sends none. */
  focus?: { asks: FocusGroup; doing: FocusGroup; waiting: FocusGroup };
  open_loops: { total: number; rows: LoopRow[] };
}

/** POST /api/v1/home/caught-up */
export interface CaughtUpResponse {
  ok: boolean;
  since: number;
  since_ms: number;
}

export type ArcadeState = 'up' | 'needs' | 'stale' | 'unknown';

/** The machine's own readings. A value nobody collected is null. */
export interface ArcadeHealth {
  state: ArcadeState;
  why: string[];
  source: string | null;
  age_s: number | null;
  cpu_pct: number | null;
  memory_pct: number | null;
  disk_pct: number | null;
  temp_c: number | null;
  uptime_s: number | null;
  failed_units: number | null;
  clock_synced: boolean | null;
  updates_pending: number | null;
  backup_ms: number | null;
}

export interface DeviceHealth {
  id: string;
  name: string;
  /** down, key_failed, stale, updating, unknown, up or off. */
  state: string;
  /** The word to show: Down, Stale, Up, ... */
  word: string;
  important: boolean;
  why?: string;
  checked_s_ago?: number;
  seen_s_ago?: number;
}

/** GET /api/v1/home/health */
export interface HealthStrip {
  at_ms: number;
  arcade: ArcadeHealth;
  portal: { server: string; web: string | null; ledger_head: number };
  devices: { worst: string | null; checked: number; off: number; targets: DeviceHealth[] };
}

// ---- /api/v1/work (crates/flynnos-portal-api, work.rs; data from flynnosd's portal_work.rs) ----

export interface WorkProjectRef {
  id: string;
  name: string;
}

/** One item in a group. Only its id, kind, plain title and status are ever sent. */
export interface WorkRow {
  id: string;
  kind: string;
  title: string;
  status: string | null;
  /** When it last changed, ms since 1970. */
  updated_ms: number;
  project: WorkProjectRef | null;
  /** Overdue and due soon: the date it is due. */
  due?: string;
  /** Next up: the ranking number the brief uses. */
  urgency?: number;
  /** Blocked: the open items it waits on. */
  blocked_by?: WorkRow[];
  /** Blocked: blockers that are not shown (people and private records). */
  other_blockers?: number;
}

export interface WorkGroup {
  /** Every item in the group; `rows` is the first few. */
  total: number;
  rows: WorkRow[];
}

/** A live claim: who holds which items, and until when. Never its token. */
export interface WorkClaim {
  claim: string;
  agent: string;
  session: string;
  expires_ms: number;
  expires_in_s: number;
  items: WorkRow[];
}

export interface WorkProject {
  id: string;
  name: string;
  status: string | null;
  /** 0 to 1, or null when it cannot be worked out. */
  progress: number | null;
  /** How many items of each group belong to it. */
  counts: Record<string, number>;
}

/** GET /api/v1/work */
export interface WorkResponse {
  /** When the server read the ledger, ms since 1970. */
  at_ms: number;
  head: number;
  working: WorkClaim[];
  waiting_on_flynn: WorkGroup;
  blocked: WorkGroup;
  next: WorkGroup;
  overdue: WorkGroup;
  due_soon: WorkGroup;
  projects: WorkProject[];
}

/** One open pull request in GET /api/v1/github. The title is outside text. */
export interface GithubPr {
  pr: number;
  title: string;
  draft: boolean;
  updated_age_s: number | null;
}

/** A job building right now. All text is outside text. */
export interface GithubJob {
  workflow: string;
  job: string;
  branch: string;
  runner: string;
  started_age_s: number | null;
}

export interface GithubRepo {
  /** owner/name, checked by the server; links are built from it and from numbers only. */
  repo: string;
  name: string;
  team: string;
  main: string;
  /** red, green or unknown (nothing observed on main yet). */
  main_state: 'red' | 'green' | 'unknown';
  main_red: string[];
  polled_age_s: number | null;
  error: string | null;
  runs: { running: number; queued: number };
  jobs: GithubJob[];
  open_prs: GithubPr[];
  open_prs_total: number;
}

/** GET /api/v1/github: PERISCOPE's last look at GitHub. */
export interface GithubStatus {
  /** Is a PERISCOPE state file set up on the server at all? */
  configured: boolean;
  /** Has PERISCOPE reported anything? */
  reported: boolean;
  /** Older than stale_after_s (or never reported): shown as such, never hidden. */
  stale: boolean;
  stale_after_s?: number;
  now_ms: number;
  /** Age of the oldest repository observation, in seconds. */
  age_s?: number | null;
  source?: string;
  provenance?: string;
  repos: GithubRepo[];
  errors: { repo: string; error: string }[];
}

/** One device operation of a plan, parsed by the server from the stored plan bytes. */
export interface PlanOpView {
  device: string;
  action: string;
  /** Lifted from args (`setting`, else `key`), when the op carries one. */
  setting: string | null;
  from: unknown;
  to: unknown;
  /** The op's whole argument object: nothing the executor sends is hidden. */
  args: Record<string, unknown>;
  /** The op's own reason, as recorded in the plan. */
  why: string;
}

/** The agent's written safety case (its words, shown beside the plan). */
export interface SafetyCaseView {
  equipment: string;
  setting: string;
  old_value: string;
  new_value: string;
  why: string;
  hazards: string;
  rollback: string;
  citations: string[];
}

/** An opened approval (crates/flynnos-auth approval::ApprovalView). */
export interface ApprovalView {
  id: string;
  summary: string;
  agent: string;
  model: string;
  class: string;
  /** The first 12 characters of the plan hash, to match by eye. */
  plan_short: string;
  ops: PlanOpView[];
  case: SafetyCaseView;
  state: string;
  created_ms: number;
  opened_ms: number | null;
  expires_ms: number;
}

/** One row of GET /approvals: one line, no case text. */
export interface PendingApproval {
  id: string;
  summary: string;
  agent: string;
  model: string;
  state: string;
  created_ms: number;
  expires_ms: number;
}

/** GET /approvals. */
export interface ApprovalsList {
  pending: PendingApproval[];
  device: { bound: boolean; this_device: boolean };
}

/** POST /approvals/{id}/open. */
export interface OpenedApprovalReply {
  ok: true;
  approval: ApprovalView;
  approve: RequestOptionsReply;
  deny: RequestOptionsReply;
}

/** POST /approvals/{id}/approve and /deny. */
export interface DecisionReply {
  ok: true;
  state: 'approved' | 'denied';
  usable_until_ms: number | null;
}
