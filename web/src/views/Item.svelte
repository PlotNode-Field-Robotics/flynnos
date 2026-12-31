<script lang="ts">
  // The item page, at a permanent address (/i/FT-21). It shows one item as
  // the server sends it (fields as text, never as HTML), who made it
  // and from what kind of source (F-065.2: a quiet mark, no banners), the
  // connected items and the history. Nothing is drawn that the server did not
  // send, so a field nobody set is simply not there (RL-16). A Codex article
  // (CDX-n) is read in the article reader (lib/Article.svelte) instead of the
  // plain field list.
  //
  // A ticket (FT-n, not an article) is edited in place (FT-542): the heading,
  // the fields its kind names (lib/ticketEdit.ts), close and reopen, and
  // comments. Each save is one command pinned to the version the page read;
  // when the ticket changed meanwhile the page reloads it, keeps what was
  // typed and says so in one line. Nothing is shown as saved until the server
  // has said it is.
  //
  // The layout is the ticket detail of FT-657: a one-line header strip, the
  // title (click to edit), one muted line of dates and parent, a question's
  // answer card, a two-column grid of the fields that are set (one column in
  // a narrow box), the description, then tabs (Activity, Links, Files,
  // History) and a comment box pinned to the bottom. It fills whatever box
  // holds it (the full page or the right pane of the desktop split) and
  // scrolls inside it; the width rules are container queries, not the window.
  import FileMore from '../lib/FileMore.svelte';
  import ForgetFile from '../lib/ForgetFile.svelte';
  import { isCodexArticle, keepArticle, keptGeneration } from '../lib/offlineArticles';
  import { untrack, tick } from 'svelte';
  import type { Attachment } from 'svelte/attachments';
  import { ApiFailure, confirmed, Unconfirmed } from '../lib/api';
  import { isPlace, REVEAL, reveal } from '../lib/anchor';
  import Article from '../lib/Article.svelte';
  import ArticleEdit from '../lib/ArticleEdit.svelte';
  import BlockedMark from '../lib/BlockedMark.svelte';
  import CommentText from '../lib/CommentText.svelte';
  import Empty from '../lib/Empty.svelte';
  import HandOff from '../lib/HandOff.svelte';
  import Linked from '../lib/Linked.svelte';
  import Markdown from '../lib/Markdown.svelte';
  import TagChips from '../lib/TagChips.svelte';
  import TicketLinks from '../lib/TicketLinks.svelte';
  import EpicChildren from '../lib/EpicChildren.svelte';
  import RecordFacts from '../lib/RecordFacts.svelte';
  import { isRecord, ruleHeading, ruleWords } from '../lib/record';
  import AssetPanel from '../lib/AssetPanel.svelte';
  import { assetWord } from '../lib/assets';
  import NotesAbout from '../lib/NotesAbout.svelte';
  import ProposalCard from '../lib/ProposalCard.svelte';
  import RetireCard from '../lib/RetireCard.svelte';
  import StillLive from '../lib/StillLive.svelte';
  import {
    categoryName,
    fieldText,
    getItem,
    blobHref,
    forgottenText,
    blobId,
    blobText,
    guessKind,
    isGuess,
    isMarkdown,
    isMarked,
    markForClaude,
    PROV,
    readable,
    readsHere,
    sizeText,
    WHAT,
    type ItemAttachment,
    type ItemComment,
    type ItemField,
    type ItemHistoryEntry,
    type ItemResponse,
  } from '../lib/item';
  import { apply, newKey, plan } from '../lib/bulk';
  import { blocks, MAX_BLOCKS } from '../lib/markdown';
  import { addAll, dropZone, MAX_FILE_MB, pick, takeHeld, type Picked } from '../lib/upload';
  import { syncIndex } from '../lib/localIndex.svelte';
  import { applyOnce } from '../lib/bulk';
  import { CLOSED, statusGroup } from '../lib/tickets';
  import { answerQuestion, MAX_ANSWER, sayAnswer } from '../lib/questionAnswer';
  import { fetchRegistry, savedRegistry, type FieldDef } from '../lib/registry';
  import { homeOf, hrefFor, itemHref, linkClick, openItem, route } from '../lib/router.svelte';
  import { status } from '../lib/status.svelte';
  import { MAX_SUBJECT } from '../lib/captureKeys.svelte';
  import {
    activityChanges,
    addComment,
    canEdit,
    changeText,
    codeWord,
    fieldLabel,
    inActivity,
    draftOf,
    editableNames,
    editorFor,
    failText,
    isOwner,
    isConflict,
    saveOp,
    titleField,
    TONE,
    updateOp,
    type Editor,
  } from '../lib/ticketEdit';

  const when = new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  const short = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
  const clock = new Intl.DateTimeFormat(undefined, { hour: '2-digit', minute: '2-digit' });

  // `stale`: the last re-read failed, so what is shown is the one before it (FT-1521)
  type Load = { phase: 'loading' } | { phase: 'ok'; item: ItemResponse; stale?: boolean } | { phase: 'missing' } | { phase: 'failed' };
  let load = $state<Load>({ phase: 'loading' });

  // the newest answer wins; a change notice refreshes in place (no flash)
  let seq = 0;
  let shown: string | null = null;
  $effect(() => {
    const id = route.id;
    void status.lastSeq;
    if (!id) {
      load = { phase: 'missing' };
      return;
    }
    const mine = ++seq;
    if (shown !== id) load = { phase: 'loading' };
    const keptGen = keptGeneration();
    getItem(id)
      .then((item) => {
        if (mine !== seq) return;
        shown = id;
        load = { phase: 'ok', item };
        // offline reading (C8): this device keeps the last 20 Codex articles opened
        if (item.article && isCodexArticle(item.id, item.kind)) {
          void keepArticle({ id: item.id, title: item.title ?? item.id, provenance: item.provenance, updated: item.updated, article: item.article }, keptGen);
        }
      })
      .catch((e: unknown) => {
        if (mine !== seq) return;
        // 401 is handled once for the whole app (back to sign-in)
        const gone = e instanceof ApiFailure && (e.status === 404 || e.status === 400);
        // a failed re-read of the item on screen keeps it, with what is open and typed
        if (!gone && load.phase === 'ok' && load.item.id === id) {
          load = { ...load, stale: true };
          return;
        }
        shown = null;
        load = gone ? { phase: 'missing' } : { phase: 'failed' };
      });
  });

  /** Is the page still on this ticket? A save that ends after Flynn moved on says nothing here. */
  const still = (id: string) => route.id === id;

  const item = $derived(load.phase === 'ok' ? load.item : null);
  const heading = $derived(item ? (item.title ?? (item.kind === 'rule' ? ruleHeading(item) : item.id)) : (route.id ?? 'Item'));

  // the kinds' field lists (status choices and the rest) come from the
  // registry: the copy on this device at once, then the server's
  let registry = $state(savedRegistry());
  $effect(() => {
    fetchRegistry()
      .then((r) => (registry = r))
      .catch(() => {
        // no registry: only the fields the item holds are offered
      });
  });
  const defs = $derived<FieldDef[]>(item ? (registry?.kinds.find((k) => k.name === item.kind)?.fields ?? []) : []);
  const editable = $derived(item ? canEdit(item) : false);
  const headField = $derived(item ? titleField(item, defs) : 'title');
  const names = $derived(item && editable ? editableNames(item, defs) : []);
  // the title is the heading; the other fields are the body
  const body = $derived(item ? item.fields.filter((f) => f.name !== headField && f.name !== 'title' && fieldText(f) !== '') : []);
  const desc = $derived(body.find((f) => f.name === 'body'));
  // answering a question (FT-1262): a pick, then one passkey check for exactly that answer
  /** The choice picked on a question (by place in its list), not yet answered. */
  let choicePick = $state<{ id: string; i: number } | null>(null);
  /** The passkey check is open. */
  let answering = $state(false);
  /** The plain line about the last answer try, for the question it was on. */
  let answerNote = $state<{ id: string; state: 'saved' | 'failed' | 'hint'; text: string } | null>(null);
  /** His own words for a question (FT-1940), kept per question. */
  let ownWords = $state<Record<string, string>>({});
  /** Questions whose answer got no clear reply: the words may have been recorded. */
  let lostAnswer = $state<Record<string, boolean>>({});
  let answerCard = $state<HTMLElement | null>(null);
  /** The answer just written on this page, kept to show the success state once the card is answered. */
  let answeredNow = $state<{ id: string; choice: string } | null>(null);

  // a question still waiting for Flynn: its choices and the AI's pick go in the answer card
  const asking = $derived(!!item && item.kind === 'question' && !item.closed && !body.some((f) => f.name === 'answer'));
  const choiceList = $derived.by((): string[] => {
    const v = body.find((f) => f.name === 'choices')?.value;
    if (Array.isArray(v)) return v.map((x: unknown) => (typeof x === 'string' ? x : JSON.stringify(x)));
    return typeof v === 'string' && v ? [v] : [];
  });
  const recommend = $derived(body.find((f) => f.name === 'recommendation'));
  const pickedI = $derived(item && choicePick && choicePick.id === item.id && choicePick.i >= 0 && choicePick.i < choiceList.length ? choicePick.i : null);
  const ownText = $derived(item ? (ownWords[item.id] ?? '') : '');
  /** The text box is open: always without choices, else after "Something else…" (place -1) or with words already in it. */
  const ownOpen = $derived(!choiceList.length || (item && choicePick?.id === item.id ? choicePick.i === -1 : ownText !== ''));
  /** Exactly what the passkey would sign, or null. */
  const answerText = $derived(pickedI !== null ? choiceList[pickedI]! : ownOpen && ownText.trim() ? ownText : null);
  const doneHere = $derived(item && answeredNow && answeredNow.id === item.id ? answeredNow : null);
  const qNote = $derived(item && answerNote && answerNote.id === item.id ? answerNote : null);
  /** What became of words still in the box of a question that no longer waits: never "not sent" when they may be on record. */
  const wordsFate = $derived.by((): 'recorded' | 'other' | 'unknown' | 'unsent' => {
    const got = body.find((f) => f.name === 'answer')?.value;
    if (got === ownText) return 'recorded';
    if (got !== undefined) return 'other';
    return item && lostAnswer[item.id] ? 'unknown' : 'unsent';
  });
  const FATE = {
    recorded: 'Your words · recorded as the answer',
    other: 'Your words · not the recorded answer',
    unknown: 'Your words · not known if they were saved',
    unsent: 'Your words · not sent',
  };
  const inCard = (name: string) => asking && (name === 'choices' || name === 'recommendation');
  // the grid: every set field but the heading, the description and what the card shows
  const props = $derived(body.filter((f) => f.name !== 'body' && !inCard(f.name)));
  // editable fields nobody has set: offered as "add", never drawn as empty values
  // (the description is not one of them: it always has its own box)
  const unset = $derived(names.filter((n) => n !== 'body' && !body.some((f) => f.name === n)));
  const comments = $derived(item?.comments ?? []);
  // an older server names none
  const blockedBy = $derived(item?.blocked_by ?? []);
  const otherBlockers = $derived(item?.other_blockers ?? 0);
  // the kinds a ticket can become (FT-664): the registry's kinds with the same
  // id prefix (a kind change stays within one prefix, the server's rule)
  const kindChoices = $derived.by((): string[] => {
    if (!item) return [];
    const prefix = item.id.split('-')[0];
    return (registry?.kinds ?? []).filter((k) => k.prefix === prefix).map((k) => k.name);
  });
  const guesses = $derived(body.filter(isGuess).length);
  // an answer without the list (an older server, a Codex article mock) has no files
  const files = $derived(item?.attachments ?? []);

  // "Read this for me": one tag, written through the Portal session. The
  // server says whether it worked; nothing is shown as marked until it has.
  let marking = $state<string | null>(null);
  let markNote = $state<{ blob: string; text: string; ok: boolean } | null>(null);
  const marked = $derived(item ? isMarked(item) : false);

  // The Codex edit view (Codex C9, FT-1036): offered only when the server
  // says some field is shown exactly as stored, and never for an article of
  // Flynn's own words (type words), which keeps them as recorded.
  let editingArticle = $state<string | null>(null);
  let articleNote = $state<{ id: string; text: string } | null>(null);
  const articleEditable = $derived(!!item?.article && item.article.type !== 'words' && (item.article.exact?.length ?? 0) > 0);

  async function articleSaved(id: string) {
    editingArticle = null;
    void syncIndex();
    const fresh = await reload(id);
    if (!still(id)) return;
    articleNote = { id, text: fresh ? `Saved: version ${fresh.v.replace('v:', '')}.` : 'Saved. Reload to see it.' };
  }

  async function readThis(a: ItemAttachment) {
    if (!item || marking) return;
    const id = item.id;
    marking = a.hash;
    markNote = null;
    try {
      await confirmed(markForClaude(id, blobId(a), `portal-readme-${crypto.randomUUID()}`));
      void syncIndex();
      if (!still(id)) return;
      markNote = { blob: a.hash, ok: true, text: 'Marked. Claude will read it the next time it looks.' };
      // the change notice refreshes the page; this makes it show at once
      const fresh = await getItem(id);
      if (route.id === fresh.id) load = { phase: 'ok', item: fresh };
    } catch (e: unknown) {
      if (!still(id)) return;
      const nothing = e instanceof ApiFailure && e.status === 422;
      markNote = {
        blob: a.hash,
        ok: false,
        text: nothing
          ? 'Only a photo or a PDF can be read.'
          : e instanceof Unconfirmed
            ? 'No clear answer came back, so it is not known whether it was marked. Try again.'
            : 'Could not mark it. Nothing was written. Try again.',
      };
    } finally {
      marking = null;
    }
  }

  // ---- adding, reading and removing files (FT-676) ----

  let fileBox = $state<HTMLInputElement>();
  let dropping = $state(false);
  /** Files on their way to a ticket. Each stays with its ticket: one that fails after Flynn moved on is still there when he comes back. */
  let sending = $state<{ ticket: string; p: Picked }[]>([]);
  const queue = $derived(sending.filter((s) => s.ticket === item?.id));
  const inFlight = $derived(sending.some((s) => s.p.state === 'waiting' || s.p.state === 'sending'));
  /** The one text file open in place: its link id and, once read, its words. */
  let reading = $state<{ link: string; text: string | null; failed: boolean } | null>(null);

  /** Send what waits for ticket `id`, then show the fresh list. */
  async function sendFiles(id: string) {
    const mine = sending.filter((s) => s.ticket === id && s.p.state === 'waiting').map((s) => s.p);
    const added = await addAll(id, mine, 'on the ticket page');
    if (added > 0 && still(id)) {
      const fresh = await reload(id);
      const what = added === 1 ? 'File added.' : `${added} files added.`;
      if (still(id) && !saving) note = { where: 'files', state: 'saved', text: fresh ? what : `${what} Reload to see it.` };
    }
    sending = sending.filter((s) => s.p.state !== 'done');
  }

  function addFiles(files: File[]) {
    if (!item || !editable || files.length === 0) return;
    const id = item.id;
    tab = 'files';
    note = note?.where === 'files' ? null : note;
    sending.push(...files.map((f) => ({ ticket: id, p: pick(f) })));
    void sendFiles(id);
  }

  function tryAgain(p: Picked) {
    if (!item) return;
    p.state = 'waiting';
    void sendFiles(item.id);
  }

  /** The sheet of 'Forget this file' (FT-1554). */
  let forgetting = $state<ForgetFile>();

  async function removeFile(a: ItemAttachment) {
    if (!item || saving) return;
    const id = item.id;
    if (!confirm(`Remove ${a.filename} from ${id}?`)) return;
    note = { where: 'files', state: 'saving', text: 'Removing' };
    try {
      await saveOp({ op: 'detach', link: a.link }, 'removed a file on the ticket page');
      if (!still(id)) return;
      if (reading?.link === a.link) reading = null;
      const fresh = await reload(id);
      if (!still(id)) return;
      note = { where: 'files', state: 'saved', text: fresh ? 'File removed.' : 'File removed. Reload to see it.' };
    } catch (err) {
      if (!still(id)) return;
      note = failedNote('files', err);
      if (err instanceof Unconfirmed) await reload(id);
    }
  }

  async function toggleRead(a: ItemAttachment) {
    if (reading?.link === a.link) {
      reading = null;
      return;
    }
    reading = { link: a.link, text: null, failed: false };
    const text = await blobText(a.hash).catch(() => null);
    // another file (or ticket) was opened meanwhile
    if (reading?.link === a.link) reading = { link: a.link, text, failed: text === null };
  }

  // leaving the page while a file is on its way asks first
  $effect(() => {
    if (!inFlight) return;
    const onLeave = (e: BeforeUnloadEvent) => e.preventDefault();
    addEventListener('beforeunload', onLeave);
    return () => removeEventListener('beforeunload', onLeave);
  });

  // ---- editing (FT-542) ----

  /** The open editor: one field at a time, pinned to the version it was opened on. */
  type Editing = { name: string; draft: string; before: string; v: string; reason?: string };
  let editing = $state<Editing | null>(null);
  /** The one plain line about the last save, shown where it happened. */
  type Note = { where: string; state: 'saving' | 'saved' | 'failed' | 'conflict' | 'unknown'; text: string };
  let note = $state<Note | null>(null);
  const saving = $derived(note?.state === 'saving');
  let commentDraft = $state('');
  /** One key per comment text until it is added, so a retry after a lost reply cannot add it twice. */
  let commentKey: { text: string; key: string } | null = null;

  const label = fieldLabel;
  const defOf = (name: string): FieldDef | undefined => defs.find((d) => d.name === name);
  /** The fields stored as a code and read as a word (the code is still what is saved). */
  const CODED = ['status', 'priority', 'kind'];
  const word = (name: string, code: string): string => (CODED.includes(name) ? codeWord(code) : code);
  /** A choice as the pick list shows it. */
  function optionText(name: string, o: string): string {
    if (name !== 'category') return word(name, o);
    // the list holds no hidden category: the ticket's own label still names the one it is in
    const own = o === editing?.before ? item?.category_label : null;
    if (own && !item?.category_labels?.[o]) return item?.area_label ? `${item.area_label} › ${own}` : own;
    return o === 'unsorted' ? 'Unsorted' : categoryName(o, item?.category_labels);
  }
  /** The categories a ticket can move to (FT-685: the server leaves hidden ones out), by name. */
  const categoryCodes = $derived(
    Object.keys(item?.category_labels ?? {}).sort((a, b) => categoryName(a, item?.category_labels).localeCompare(categoryName(b, item?.category_labels))),
  );
  /** The choices of a list field, with the stored value kept even if the list no longer has it. */
  function choices(name: string, current: string): string[] {
    const opts = name === 'kind' ? kindChoices : name === 'category' ? categoryCodes : (defOf(name)?.options ?? []);
    return current && !opts.includes(current) ? [current, ...opts] : opts;
  }

  /** Put the cursor in an editor when it opens. */
  const focusIn: Attachment<HTMLElement> = (el) => {
    el.focus();
  };

  /** How the open field is edited. Worked out as it is drawn, so the kind's choices show once the registry arrives. */
  function editorOf(e: Editing): Editor {
    if (e.name === headField) return 'text';
    if (e.name === 'kind' || (e.name === 'category' && categoryCodes.length > 0)) return 'select';
    return editorFor(e.name, defOf(e.name), item?.fields.find((x) => x.name === e.name), e.before);
  }

  /** A field's value as its editor holds it: the heading, the kind, or the stored field. */
  function currentOf(it: ItemResponse, name: string): string {
    if (name === 'kind') return it.kind;
    const f = it.fields.find((x) => x.name === name);
    return name === headField ? (it.title ?? draftOf(f)) : draftOf(f);
  }

  function startEdit(name: string) {
    if (!item || saving) return;
    const before = currentOf(item, name);
    editing = { name, draft: before, before, v: item.v };
    note = null;
    copied = false;
  }

  /**
   * A finished status picked in the open Status list (FT-1940): it waits for
   * its own button, since an arrow key or a typed letter changes a list too.
   */
  const confirming = $derived(
    editing?.name === 'status' && editing.draft !== editing.before && CLOSED.has(editing.draft) && !(asking && editing.draft === 'answered') ? editing.draft : null,
  );
  /** Dropping an open question needs his reason (rule TK-016). */
  const needReason = $derived(confirming !== null && asking);

  /** A pick list saves as soon as a choice is made (Escape still cancels before that). */
  function picked() {
    if (editing && editing.draft !== editing.before && confirming === null) void saveEdit();
  }

  function cancelEdit() {
    if (saving) return;
    editing = null;
  }

  function keys(e: KeyboardEvent) {
    if (e.key === 'Escape') {
      e.preventDefault();
      cancelEdit();
    } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void saveEdit();
    }
  }

  /** Enter on a pick list never submits its form: only a button confirms (FT-1940). */
  function pickKeys(e: KeyboardEvent) {
    if (e.key === 'Enter') e.preventDefault();
    else keys(e);
  }

  /** Read the item again and show it. Null when the read failed. */
  async function reload(id: string): Promise<ItemResponse | null> {
    try {
      const fresh = await getItem(id);
      if (route.id === fresh.id) load = { phase: 'ok', item: fresh };
      return fresh;
    } catch {
      return null;
    }
  }

  const CONFLICT = 'Someone else changed this ticket since you opened it. It is reloaded with their change; nothing of yours was saved.';

  /** A kind change refused because the ticket sits in a hidden category (TK-005): what to do, or '' when that is not why. */
  function kindBlocked(err: unknown): string {
    const code = item ? draftOf(item.fields.find((f) => f.name === 'category')) : '';
    const hidden = code !== '' && code !== 'unsorted' && categoryCodes.length > 0 && !categoryCodes.includes(code);
    if (!hidden || !(err instanceof ApiFailure) || !err.problems.some((p) => /\bcategory\b/.test(p))) return '';
    return `This ticket is in “${item?.category_label ?? code}”, a hidden category, so its kind cannot change. Pick another category first, then change the kind. Nothing was saved.`;
  }

  /** The note of a failed save: a lost answer is not called "not saved" (FT-1524). */
  function failedNote(where: string, err: unknown, at = ''): Note {
    const unknown = err instanceof Unconfirmed;
    if (unknown && at) unsure[at] = true;
    return { where, state: unknown ? 'unknown' : 'failed', text: failText(err) };
  }

  /** The `id@version` of saves that got no answer: a later conflict there may be with that very save. */
  const unsure: Record<string, true> = {};
  const conflictText = (at: string) =>
    unsure[at] ? 'This ticket changed since you opened it, perhaps by your own earlier save that got no answer. It is reloaded.' : CONFLICT;

  async function saveEdit() {
    if (!item || !editing || saving) return;
    const e = editing;
    if (e.name === 'subject' && e.draft.trim().length > MAX_SUBJECT) {
      note = { where: e.name, state: 'failed', text: `The subject is at most ${MAX_SUBJECT} characters. Nothing was saved.` };
      return;
    }
    if (e.name === headField && e.draft.trim() === '') {
      note = { where: e.name, state: 'failed', text: 'The title cannot be empty. Nothing was saved.' };
      return;
    }
    if (needReason && !e.reason?.trim()) return;
    const id = item.id;
    const statusBefore = currentOf(item, 'status');
    // statuses the server is sure to refuse for an open question are not sent (FT-1940)
    if (e.name === 'status' && asking && e.draft !== e.before) {
      if (e.draft === 'answered') {
        editing = null;
        void toAnswerCard('To mark this answered, answer it here. Nothing was sent.');
        return;
      }
      if (e.draft === 'asked') {
        editing = null;
        note = { where: e.name, state: 'failed', text: 'A question becomes Asked only when it is asked of you. Nothing was sent.' };
        return;
      }
    }
    const recut = recutOps(item, e);
    const op = recut ? null : (statusOp(item, e) ?? updateOp(id, e.v, e.name, editorOf(e), e.draft, e.before));
    const ops = recut ?? (op ? [op] : null);
    if (!ops) {
      editing = null;
      return;
    }
    note = { where: e.name, state: 'saving', text: 'Saving' };
    try {
      await applyOnce(ops, `edited ${e.name} on the ticket page`);
      void syncIndex();
      if (!still(id)) return;
      const fresh = await reload(id);
      if (!still(id)) return;
      editing = null;
      let text = fresh ? 'Saved.' : 'Saved. Reload to see it.';
      // a kind change may move the status: the server picks one the new kind has (FT-664)
      const statusNow = fresh ? currentOf(fresh, 'status') : statusBefore;
      if (e.name === 'kind' && fresh && statusNow !== statusBefore) {
        text = `Saved. Status is now ${word('status', statusNow) || '(not set)'}: a ${e.draft} has no ${word('status', statusBefore)}.`;
      }
      note = { where: e.name, state: 'saved', text };
    } catch (err) {
      if (!still(id)) return;
      if (isConflict(err)) {
        // keep what was typed: the editor stays open, now pinned to the fresh version
        const fresh = await reload(id);
        if (!still(id)) return;
        // say what the other writer left, so a second save is not a blind overwrite
        let now = '';
        if (fresh && editing) {
          now = currentOf(fresh, e.name);
          editing = { ...editing, v: fresh.v, before: now };
        }
        const shownNow = !fresh ? 'Reload to see it.' : now === '' ? 'Now: (not set).' : `Now: ${now.length > 200 ? `${now.slice(0, 200)}…` : now}`;
        note = { where: e.name, state: 'conflict', text: `${conflictText(`${id}@${e.v}`)} ${shownNow} Your text is still in the box: save again to write it.` };
      } else {
        const blocked = e.name === 'kind' && kindBlocked(err);
        note = blocked ? { where: e.name, state: 'failed', text: blocked } : failedNote(e.name, err, `${id}@${e.v}`);
        // a refused status closes its pick list, so the ticket shows what it still is
        if (e.name === 'status' && !needReason && err instanceof ApiFailure && !(err instanceof Unconfirmed) && err.status === 422) editing = null;
        // show what the server has; the editor stays pinned, so Save asks for the same write
        if (err instanceof Unconfirmed) await reload(id);
      }
    }
  }

  /**
   * From one finished group to the other (done, canceled): a reopen and a close
   * in one plan, or the old resolution would stay (FT-1940). Else null.
   */
  function recutOps(it: ItemResponse, e: Editing): Record<string, unknown>[] | null {
    if (e.name !== 'status' || !it.closed || !CLOSED.has(e.draft)) return null;
    const to = statusGroup(it.kind, e.draft);
    if (to === null || statusGroup(it.kind, e.before) === to) return null;
    const at = { id: it.id, expected_version: e.v };
    return [{ op: 'reopen', ...at }, { op: 'close', status: e.draft, ...at }];
  }

  /** A status in or out of the finished ones moves by close or reopen, never by update (rule TK-001). */
  function statusOp(it: ItemResponse, e: Editing): Record<string, unknown> | null {
    if (e.name !== 'status' || !e.draft || e.draft === e.before || CLOSED.has(e.draft) === !!it.closed) return null;
    const op = { op: it.closed ? 'reopen' : 'close', id: it.id, expected_version: e.v, status: e.draft };
    // a question closed with no answer needs a reason (rule TK-016)
    return needReason ? { ...op, reason: e.reason!.trim() } : op;
  }

  /** Bring the answer card to view, with one plain line in it. */
  async function toAnswerCard(text: string) {
    if (!item) return;
    note = null;
    answerNote = { id: item.id, state: 'hint', text };
    await tick();
    answerCard?.scrollIntoView({ block: 'center' });
    (answerCard?.querySelector('textarea') ?? answerCard)?.focus({ preventScroll: true });
  }

  async function answerWithPasskey() {
    if (!item || answering || answerText === null) return;
    const id = item.id;
    const choice = answerText;
    answering = true;
    answerNote = null;
    try {
      await answerQuestion(id, item.v, choice);
      void syncIndex();
      answeredNow = { id, choice };
      choicePick = null;
      delete ownWords[id];
      answerNote = { id, state: 'saved', text: 'Answered. Saved with your passkey.' };
      await reload(id);
    } catch (err) {
      answerNote = { id, state: 'failed', text: sayAnswer(err) };
      // no clear reply: it may be written, so read the question again
      if (err instanceof Unconfirmed) {
        lostAnswer[id] = true;
        await reload(id);
      }
      // a changed question: show it as it is now
      if (err instanceof ApiFailure && (err.status === 409 || err.code === 'conflict')) await reload(id);
    } finally {
      answering = false;
    }
  }

  async function toggleClosed() {
    if (!item || saving) return;
    const id = item.id;
    const closing = !item.closed;
    // closing an open question as done is the owner's answer (rule TK-015)
    if (asking) {
      editing = null;
      void toAnswerCard('To close this question, answer it here, or set Status to Dropped. Nothing was sent.');
      return;
    }
    const op = { op: closing ? 'close' : 'reopen', id, expected_version: item.v };
    editing = null;
    copied = false;
    note = { where: 'close', state: 'saving', text: closing ? 'Closing' : 'Reopening' };
    try {
      await saveOp(op, closing ? 'closed on the ticket page' : 'reopened on the ticket page');
      void syncIndex();
      if (!still(id)) return;
      const fresh = await reload(id);
      if (!still(id)) return;
      const done = closing ? 'Closed.' : 'Reopened.';
      note = { where: 'close', state: 'saved', text: fresh ? done : `${done} Reload to see it.` };
    } catch (err) {
      if (!still(id)) return;
      if (isConflict(err)) {
        await reload(id);
        note = { where: 'close', state: 'conflict', text: `${conflictText(`${id}@${op.expected_version}`)} Look again, then press the button again if you still want to.` };
      } else {
        note = failedNote('close', err, `${id}@${op.expected_version}`);
        if (err instanceof Unconfirmed) await reload(id);
      }
    }
  }

  /**
   * Setting the parent gives the ticket a new version. An editor left open
   * moves on to it, when its own field is still what it was opened on, so our
   * own change is not taken for someone else's.
   */
  function keepPin(was: ItemResponse, fresh: ItemResponse) {
    if (editing && editing.v === was.v && currentOf(fresh, editing.name) === editing.before) editing = { ...editing, v: fresh.v };
  }

  /**
   * One write from the Links tab (FT-690): a link added or removed, or the
   * parent. Planned first, so the server's own checks answer before anything
   * is written. True when it was taken; the ticket is read again either way.
   * A field or description being edited stays open with what was typed.
   */
  async function saveLinks(op: Record<string, unknown>, doing: string, done: string): Promise<boolean> {
    if (!item || saving) return false;
    const id = item.id;
    const was = item;
    copied = false;
    note = { where: 'links', state: 'saving', text: doing };
    try {
      const reason = 'changed links on the ticket page';
      const p = await plan([op], reason);
      if (p.noChange) {
        // the server takes it but it would do nothing (the link is already there): its words say which
        await reload(id);
        if (still(id)) note = { where: 'links', state: 'failed', text: `${p.noChange}. Nothing was changed.` };
        return false;
      }
      await confirmed(apply(p.planId, reason));
      void syncIndex();
      if (!still(id)) return true;
      const fresh = await reload(id);
      if (fresh) keepPin(was, fresh);
      if (still(id)) note = { where: 'links', state: 'saved', text: fresh ? done : `${done} Reload to see it.` };
      return true;
    } catch (err) {
      if (!still(id)) return false;
      const fresh = await reload(id);
      if (!still(id)) return false;
      if (err instanceof Unconfirmed) {
        // the change was sent and its answer was lost: it may be written
        void syncIndex();
        if (fresh) keepPin(was, fresh);
        const look = fresh ? 'The list below shows what the server has now: look at it before you try again.' : 'Reload the page and look at the list before you try again.';
        note = { where: 'links', state: 'unknown', text: `No clear answer came back, so it is not known whether this was saved. ${look}` };
        return false;
      }
      note = isConflict(err)
        ? { where: 'links', state: 'conflict', text: `${CONFLICT} Look again, then try again if you still want to.` }
        : { where: 'links', state: 'failed', text: failText(err) };
      return false;
    }
  }

  /** The tag words of the tags field. */
  const tagList = (f: ItemField): string[] => (Array.isArray(f.value) ? f.value.filter((t): t is string => typeof t === 'string') : []);

  /** Save the tag chips' new list (FT-673): one update, pinned to the version the page read. */
  async function saveTags(next: string[]) {
    if (!item || saving) return;
    const id = item.id;
    const before = draftOf(item.fields.find((x) => x.name === 'tags'));
    const op = updateOp(id, item.v, 'tags', 'tags', next.join(', '), before);
    if (!op) return;
    editing = null;
    copied = false;
    note = { where: 'tags', state: 'saving', text: 'Saving' };
    try {
      await saveOp(op, 'edited tags on the ticket page');
      void syncIndex();
      if (!still(id)) return;
      const fresh = await reload(id);
      if (!still(id)) return;
      note = { where: 'tags', state: 'saved', text: fresh ? 'Saved.' : 'Saved. Reload to see it.' };
    } catch (err) {
      if (!still(id)) return;
      if (isConflict(err)) {
        await reload(id);
        note = { where: 'tags', state: 'conflict', text: `${conflictText(`${id}@${op.expected_version}`)} Look at the tags again, then change them again if you still want to.` };
      } else {
        note = failedNote('tags', err, `${id}@${String(op.expected_version)}`);
        if (err instanceof Unconfirmed) await reload(id);
      }
    }
  }

  // a success line goes away on its own after a few seconds (FT-662); a
  // refusal or a conflict stays until the next action, because it asks for one
  const NOTE_MS = 4000;
  $effect(() => {
    const n = note;
    if (!n || n.state !== 'saved') return;
    const t = setTimeout(() => {
      if (note === n) note = null;
    }, NOTE_MS);
    return () => clearTimeout(t);
  });
  $effect(() => {
    if (!copied) return;
    const t = setTimeout(() => (copied = false), NOTE_MS);
    return () => clearTimeout(t);
  });
  $effect(() => {
    const m = markNote;
    if (!m || !m.ok) return;
    const t = setTimeout(() => {
      if (markNote === m) markNote = null;
    }, NOTE_MS);
    return () => clearTimeout(t);
  });

  // ---- the layout (FT-657) ----

  type Tab = 'activity' | 'links' | 'files' | 'history';
  let tab = $state<Tab>('activity');
  let menuOpen = $state(false);
  let handOpen = $state(false);
  let addOpen = $state(false);
  let copied = $state(false);

  /** Who made it, in the strip: "Flynn", "Agent · claude", "Outside · conn". */
  const whoText = (p: { prov: keyof typeof PROV; by: string }) => {
    if (p.prov === 'flynn') return PROV.flynn.word;
    // the watcher's own name, "up", says nothing by itself (FT-2010)
    if (p.prov === 'outside' && p.by === 'up') return 'Added by the up/down watch';
    return `${PROV[p.prov].word} · ${p.by}`;
  };

  /** A long value (Markdown, a checklist, a long line) takes the grid's full width. */
  const wide = (f: ItemField) => ['markdown', 'checklist', 'object'].includes(f.type) || fieldText(f).length > 48 || fieldText(f).includes('\n');

  /** The plain state word of the strip: what the server holds is what is shown. */
  const saveState = $derived.by((): { word: string; state: string } => {
    if (note?.state === 'saving') return { word: 'Saving', state: 'saving' };
    if (note?.state === 'failed' || note?.state === 'conflict') return { word: 'Not saved', state: 'failed' };
    if (note?.state === 'unknown') return { word: 'Not confirmed', state: 'failed' };
    if (editing) return { word: 'Editing', state: 'editing' };
    return { word: 'Saved', state: 'saved' };
  });

  // the Activity tab: comments oldest first, with the status, priority, tags,
  // kind and description changes between them as small lines (FT-673)
  type Act = { t: number; comment: ItemComment; change?: undefined } | { t: number; change: ItemHistoryEntry; comment?: undefined };
  const activity = $derived.by((): Act[] => {
    if (!item) return [];
    const out: Act[] = comments.map((c) => ({ t: c.t, comment: c }));
    for (const h of item.history) {
      if (inActivity(h)) out.push({ t: h.t, change: h });
    }
    return out.sort((a, b) => a.t - b.t);
  });

  // agent runs (FT-658): two or more agent entries in a row by the same writer,
  // with nothing from anyone else between them, fold into one line. The item
  // answer carries no run or session id, so a run is writer + adjacency here.
  // Flynn's comments and outside entries never fold.
  type Row = { a: Act } | { run: Act[]; by: string; key: string };
  const actBy = (a: Act) => (a.comment ? a.comment.by : a.change!.by);
  const actProv = (a: Act) => (a.comment ? a.comment.prov : a.change!.prov);
  const rows = $derived.by((): Row[] => {
    // first gather runs of the same agent writer, then keep only the ones of two or more
    const groups: Act[][] = [];
    for (const a of activity) {
      const g = groups.at(-1);
      const prev = g?.at(-1);
      if (g && prev && actProv(a) === 'agent' && actProv(prev) === 'agent' && actBy(a) === actBy(prev)) g.push(a);
      else groups.push([a]);
    }
    return groups.map((g): Row => {
      const [first] = g;
      if (g.length < 2 || !first) return { a: first! };
      return { run: g, by: actBy(first), key: `${actBy(first)}@${first.t}` };
    });
  });
  // what Flynn opened or closed; a run he has not touched is folded, except the
  // newest when it is the last thing on the page, so the latest agent word reads without a click
  let runOpen = $state<Record<string, boolean>>({});
  const isOpen = (r: { key: string }, last: boolean) => runOpen[r.key] ?? last;
  function runSpan(run: Act[]): string {
    const a = new Date(run[0]?.t ?? 0);
    const b = new Date(run.at(-1)?.t ?? 0);
    const sameDay = a.toDateString() === b.toDateString();
    return sameDay ? `${short.format(a)}–${clock.format(b)}` : `${short.format(a)} – ${short.format(b)}`;
  }
  // the History tab (FT-665): the ticket's whole trail, newest first: every
  // recorded change (who, when, what kind, which fields, why) and every comment
  type Trail = { t: number; key: string; h: ItemHistoryEntry; c?: undefined } | { t: number; key: string; c: ItemComment; h?: undefined };
  const trail = $derived.by((): Trail[] => {
    if (!item) return [];
    const out: Trail[] = [...item.history.map((h) => ({ t: h.t, key: `h${h.seq}`, h })), ...comments.map((c) => ({ t: c.t, key: `c${c.no}`, c }))];
    return out.sort((a, b) => b.t - a.t);
  });
  const excerpt = (s: string) => {
    const one = s.replace(/\s+/g, ' ').trim();
    return one.length > 140 ? `${one.slice(0, 140)}…` : one;
  };
  // an epic's children have their own section above the tabs (N12)
  const epic = $derived(item?.kind === 'epic');
  const linkCount = $derived(item ? (item.parent ? 1 : 0) + (epic ? 0 : item.children.length) + item.links.length : 0);
  /** Of those, the ones made from a mention in some text: counted apart. */
  const mentionCount = $derived(item?.links.filter((l) => l.from_text).length ?? 0);
  const canHand = $derived(!!item && item.id.startsWith('FT-') && item.kind !== 'idea' && !item.closed);

  /** Open the tab and the folded run that hold what an address points at. */
  function unfold(anchor: string) {
    if (anchor.startsWith('file-')) tab = 'files';
    const no = /^c(\d+)$/.exec(anchor)?.[1];
    if (!no) return;
    tab = 'activity';
    for (const r of rows) {
      if ('run' in r && r.run.some((a) => a.comment?.no === Number(no))) runOpen[r.key] = true;
    }
  }
  // once per item read: a later refresh does not scroll the page again
  const readId = $derived(item?.id);
  $effect(() => {
    if (!readId) return;
    const asked = (e: Event) => untrack(() => unfold((e as CustomEvent<string>).detail));
    addEventListener(REVEAL, asked);
    // a heading in any script comes percent-encoded
    const anchor = location.hash.slice(1).replace(/(%[0-9A-F]{2})+/gi, (x) => decodeURIComponent(x));
    if (isPlace(anchor)) untrack(() => reveal(anchor));
    return () => removeEventListener(REVEAL, asked);
  });

  function pickTab(t: Tab) {
    tab = t;
  }

  /** Arrow keys move along the tabs, as a tab list does. */
  const TABS: Tab[] = ['activity', 'links', 'files', 'history'];
  function tabKeys(e: KeyboardEvent) {
    const i = TABS.indexOf(tab);
    let next = -1;
    if (e.key === 'ArrowRight') next = (i + 1) % TABS.length;
    else if (e.key === 'ArrowLeft') next = (i + TABS.length - 1) % TABS.length;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = TABS.length - 1;
    if (next < 0) return;
    e.preventDefault();
    tab = TABS[next]!;
    document.getElementById(`tab-${tab}`)?.focus();
  }

  async function copyLink() {
    if (!item) return;
    try {
      await navigator.clipboard.writeText(new URL(itemHref(item.id), location.origin).href);
      copied = true;
    } catch {
      copied = false;
    }
    menuOpen = false;
  }

  function outside(e: MouseEvent) {
    if (menuOpen && !(e.target instanceof Element && e.target.closest('.more'))) menuOpen = false;
    if (addOpen && !(e.target instanceof Element && e.target.closest('.addcell'))) addOpen = false;
  }

  function escape(e: KeyboardEvent) {
    if (e.key !== 'Escape') return;
    menuOpen = false;
    addOpen = false;
  }

  /** Cmd or Ctrl with Enter sends the comment. */
  function commentKeys(e: KeyboardEvent & { currentTarget: HTMLTextAreaElement }) {
    if (e.key !== 'Enter' || !(e.metaKey || e.ctrlKey)) return;
    e.preventDefault();
    e.currentTarget.form?.requestSubmit();
  }

  async function sendComment(ev: SubmitEvent) {
    ev.preventDefault();
    const text = commentDraft.trim();
    if (!item || !text || saving) return;
    const id = item.id;
    copied = false;
    note = { where: 'comment', state: 'saving', text: 'Adding' };
    try {
      if (commentKey?.text !== text) commentKey = { text, key: newKey() };
      await addComment(id, text, commentKey.key);
      void syncIndex();
      if (!still(id)) return;
      commentKey = null;
      commentDraft = '';
      const fresh = await reload(id);
      if (!still(id)) return;
      note = { where: 'comment', state: 'saved', text: fresh ? 'Comment added.' : 'Comment added. Reload to see it.' };
    } catch (err) {
      if (!still(id)) return;
      // the text stays in the box
      note = failedNote('comment', err);
    }
  }

  // per-ticket state (FT-662): what is typed, opened or said about one ticket
  // belongs to that ticket. The desktop split keeps this page mounted while
  // the address moves from ticket to ticket, so a new id starts clean (no
  // "Closed." or open editor carried over from the last one). A pre effect
  // runs at once when it is made, so it sits after every state it resets.
  let stateFor: string | null = null;
  $effect.pre(() => {
    const id = route.id;
    if (id === stateFor) return;
    stateFor = id;
    editing = null;
    note = null;
    commentDraft = '';
    commentKey = null;
    markNote = null;
    tab = 'activity';
    menuOpen = false;
    handOpen = false;
    addOpen = false;
    copied = false;
    runOpen = {};
    reading = null;
    // files a new ticket was made without: they wait here, on its Files tab
    const left = id ? takeHeld(id) : [];
    if (id && left.length > 0) {
      untrack(() => sending.push(...left.map((p) => ({ ticket: id, p }))));
      tab = 'files';
    }
  });
</script>

<svelte:window onclick={outside} onkeydown={escape} />

{#snippet actEntry(a: Act)}
  {#if a.comment}
    {@const c = a.comment}
    <li class="cm" class:owner={c.prov === 'flynn'} data-comment={c.no} data-testid="comment" data-prov={c.prov}>
      <div class="h">
        <b class="prov" data-prov={c.prov} title={PROV[c.prov].means}>{whoText(c)}</b> · {short.format(new Date(c.t))}
      </div>
      <CommentText source={c.body} />
    </li>
  {:else if a.change}
    {@const h = a.change}
    {@const cs = activityChanges(h)}
    <li class="change mono" data-testid="status-change" data-prov={h.prov}>
      {cs.length ? cs.map(changeText).join('; ') : h.what === 'changed' ? 'status changed' : (WHAT[h.what] ?? h.what).toLowerCase()} · {h.prov === 'flynn' ? 'Flynn' : h.by} · {short.format(new Date(h.t))}
    </li>
  {/if}
{/snippet}

{#snippet noteLine(where: string)}
  {#if note && note.where === where}
    <p
      class="note"
      class:bad={note.state === 'failed' || note.state === 'conflict' || note.state === 'unknown'}
      role={note.state === 'saving' || note.state === 'saved' ? 'status' : 'alert'}
      data-testid="save-note"
      data-state={note.state}
    >
      {note.text}
    </p>
  {/if}
{/snippet}

{#snippet fieldEditor(e: Editing)}
  <form
    class="editor"
    data-editor={e.name}
    onsubmit={(ev) => {
      ev.preventDefault();
      void saveEdit();
    }}
  >
    <label class="sr-only" for="edit-{e.name}">{label(e.name)}</label>
    {#if editorOf(e) === 'select'}
      {@const opts = choices(e.name, e.before)}
      <!-- a pick list saves as soon as a choice is made; Escape cancels -->
      <select
        id="edit-{e.name}"
        value={e.draft}
        disabled={saving}
        onkeydown={pickKeys}
        onchange={(ev) => {
          if (editing) editing.draft = ev.currentTarget.value;
          picked();
        }}
        {@attach focusIn}
      >
        <!-- one "None" only: a list that has its own none code needs no empty choice; the kind is never empty -->
        {#if e.name !== 'kind' && !opts.includes('none')}<option value="">{e.before === '' ? 'Choose…' : '(not set)'}</option>{/if}
        {#each opts as o (o)}<option value={o}>{optionText(e.name, o)}</option>{/each}
      </select>
    {:else if editorOf(e) === 'markdown'}
      <textarea id="edit-{e.name}" bind:value={e.draft} rows="8" disabled={saving} autocapitalize="sentences" onkeydown={keys} {@attach focusIn}></textarea>
      <span class="hint">Markdown: **bold**, *italic*, - lists, # headings.</span>
    {:else if editorOf(e) === 'date'}
      <input id="edit-{e.name}" type="date" bind:value={e.draft} disabled={saving} onkeydown={keys} {@attach focusIn} />
    {:else}
      <input id="edit-{e.name}" type="text" bind:value={e.draft} disabled={saving} autocomplete="off" onkeydown={keys} {@attach focusIn} />
      {#if e.name === 'subject' && e.draft.length >= MAX_SUBJECT - 20}<span class="hint" class:over={e.draft.length >= MAX_SUBJECT} data-testid="subject-count" aria-live="polite">{e.draft.length}/{MAX_SUBJECT}</span>{/if}
      {#if editorOf(e) === 'tags'}<span class="hint">Separate tags with commas.</span>{/if}
    {/if}
    {#if e.name === 'status' && confirming !== null}
      {@const to = word('status', confirming)}
      <p class="confirm" role="status" data-testid="close-confirm">{item?.closed ? `Change to ${to}?` : `Close as ${to}?`}</p>
      {#if needReason}
        <label class="sr-only" for="drop-reason">Why drop it</label>
        <input id="drop-reason" type="text" maxlength="200" placeholder="A short reason" autocomplete="off" disabled={saving} bind:value={e.reason} onkeydown={keys} />
      {/if}
    {/if}
    <div class="actions">
      <!-- after a lost answer a pick list has a button too: the same pick again fires no change -->
      {#if e.name === 'status' && confirming !== null}
        <button class="btn btn-primary" type="submit" disabled={saving || (needReason && !e.reason?.trim())} onkeydown={keys}
          >{saving ? 'Saving' : `${item?.closed ? 'Change to' : 'Close as'} ${word('status', confirming)}`}</button
        >
      {:else if editorOf(e) !== 'select' || (note?.state === 'unknown' && note.where === e.name)}
        <button class="btn btn-primary" type="submit" disabled={saving || (e.name === 'subject' && e.draft.trim().length > MAX_SUBJECT)}>{saving ? 'Saving' : 'Save'}</button>
      {:else if saving}
        <span class="hint" role="status">Saving</span>
      {/if}
      <button class="btn" type="button" onclick={cancelEdit} onkeydown={keys} disabled={saving}>Cancel</button>
    </div>
  </form>
{/snippet}

<!-- one value, as text: a guess (an agent wrote it) or an unknown writer gets the dotted underline -->
{#snippet plain(f: ItemField, text: string)}
  <!-- a long value is not underlined line by line: its label carries a badge instead (guessBadge) -->
  {#if wide(f)}<Linked {text} />{:else if guessKind(f) === 'guess'}<span class="guess" data-testid="ai-guess" title="An AI guess: an agent wrote this. Not confirmed yet.">{text}</span>{:else if guessKind(f) === 'unknown'}<span class="guess" data-testid="unknown-source" title="Who wrote this is not known. Not confirmed.">{text}</span>{:else}{text}{/if}
{/snippet}

<!-- the mark of a long value (the description, Markdown, a checklist, long text): one small badge by
     its heading or label, never a dotted underline under every line -->
{#snippet guessBadge(f: ItemField)}
  {#if guessKind(f) === 'guess'}<span class="badge" data-testid="ai-badge" title="An AI guess: an agent wrote this. Not confirmed yet.">AI · unconfirmed</span
    >{:else if guessKind(f) === 'unknown'}<span class="badge" data-testid="unknown-badge" title="Who wrote this is not known. Not confirmed.">unconfirmed</span>{/if}
{/snippet}

<!-- one row per entry, from the entries themselves: an entry's words can never make another row -->
{#snippet checklist(f: ItemField)}
  <ul class="checks">
    {#each Array.isArray(f.value) ? f.value : [] as entry, i (i)}
      {@const c = entry as { text?: unknown; done?: unknown }}
      <li><span role="img" aria-label={c.done === true ? 'Done' : 'Not done'}>{c.done === true ? '☑' : '☐'}</span> <Linked text={String(c.text ?? '')} /></li>
    {/each}
  </ul>
{/snippet}

{#snippet markdown(f: ItemField)}
  <Markdown source={fieldText(f)} />
{/snippet}

<!-- a field's value as the grid draws it: status a pill, priority a dot, tags chips -->
{#snippet value(f: ItemField)}
  {#if ruleWords(item?.kind, f.name, f.value)}
    <span data-field={f.name} data-code={fieldText(f)} data-prov={f.prov ?? undefined}>{@render plain(f, ruleWords(item?.kind, f.name, f.value) ?? '')}</span>
  {:else if f.name === 'status'}
    <span class="st" data-tone={TONE[fieldText(f)] ?? 'todo'} data-field={f.name} data-code={fieldText(f)} data-prov={f.prov ?? undefined}>{@render plain(f, word(f.name, fieldText(f)))}</span>
  {:else if f.name === 'priority'}
    <span class="pr" data-tone={fieldText(f)} data-field={f.name} data-code={fieldText(f)} data-prov={f.prov ?? undefined}>{@render plain(f, word(f.name, fieldText(f)))}</span>
  {:else if f.name === 'tags' && Array.isArray(f.value)}
    <span class="tags" data-field={f.name} data-prov={f.prov ?? undefined}>
      {#each f.value as t, i (i)}<span class="tag">{typeof t === 'string' ? t : JSON.stringify(t)}</span>{/each}
    </span>
  {:else if f.name === 'category' && item?.category_label}
    <span data-field={f.name} data-prov={f.prov ?? undefined}>{#if item.area_label}<span class="area" data-testid="category-area">{`${item.area_label} › `}</span>{/if}{@render plain(f, item.category_label)}</span>
  {:else if item?.asset && (f.name === 'type' || f.name === 'lifecycle' || f.name === 'confirm')}
    <span data-field={f.name} data-code={fieldText(f)} data-prov={f.prov ?? undefined}>{@render plain(f, assetWord(fieldText(f)))}</span>
  {:else if f.name === 'waiting_on' && isOwner(f.value)}
    <span data-field={f.name} data-prov={f.prov ?? undefined}>{@render plain(f, 'you')}</span>
  {:else}
    <span class:due={f.name === 'due'} data-field={f.name} data-prov={f.prov ?? undefined}>{@render plain(f, fieldText(f))}</span>
  {/if}
{/snippet}

{#snippet historyList()}
  {#if trail.length === 0}
    <p class="quiet">No changes are recorded.</p>
  {:else}
    <!-- the whole trail, newest first: every change and every comment, with who and when -->
    <ol class="history">
      {#each trail as r (r.key)}
        {#if r.h}
          {@const h = r.h}
          <li data-prov={h.prov} data-testid="history-row" data-what={h.what}>
            {#if h.changes?.length}
              <!-- old → new for each field (FT-673); the description only says it was edited -->
              <span class="what">{#each h.changes as c, k (k)}<span class="chg" data-testid="history-change" data-field={c.field}>{changeText(c)}</span>{/each}</span>
            {:else}
              <span class="what">{WHAT[h.what] ?? h.what}{h.fields.length ? `: ${h.fields.join(', ')}` : ''}</span>
            {/if}
            <span class="prov" data-prov={h.prov} title={PROV[h.prov].means}>{PROV[h.prov].word}{h.prov === 'flynn' ? '' : `, ${h.by}`}</span>
            <span class="hint">{when.format(new Date(h.t))}</span>
            {#each h.why as w, i (i)}<span class="why">{w}</span>{/each}
          </li>
        {:else if r.c}
          {@const c = r.c}
          <li data-prov={c.prov} data-testid="history-row" data-what="comment">
            <span class="what">Comment added</span>
            <span class="prov" data-prov={c.prov} title={PROV[c.prov].means}>{PROV[c.prov].word}{c.prov === 'flynn' ? '' : `, ${c.by}`}</span>
            <span class="hint">{when.format(new Date(c.t))}</span>
            <span class="why">{excerpt(c.body)}</span>
          </li>
        {/if}
      {/each}
    </ol>
  {/if}
{/snippet}

<!-- the Files tab: the button, the files on their way (or not added, and why), then the files -->
{#snippet filesTab()}
  {#if editable}
    <div class="addrow">
      <button class="btn" type="button" data-testid="add-file" onclick={() => fileBox?.click()}>Add file</button>
      <span class="hint">Or drop files here. At most {MAX_FILE_MB} MB each.</span>
      <input
        bind:this={fileBox}
        type="file"
        multiple
        hidden
        data-testid="file-input"
        onchange={(e) => {
          addFiles([...(e.currentTarget.files ?? [])]);
          // the same file can be picked again
          e.currentTarget.value = '';
        }}
      />
    </div>
  {/if}
  {#if queue.length}
    <ul class="rows" data-testid="uploads">
      {#each queue as { p } (p.key)}
        <li data-state={p.state}>
          <span class="file">{p.file.name}</span>
          <span class="hint">{sizeText(p.file.size)}</span>
          {#if p.state === 'failed'}
            <span class="note bad" role="alert">Not added. {p.error}</span>
            {#if !p.hopeless}<button class="btn" type="button" aria-label="Try again: {p.file.name}" onclick={() => tryAgain(p)}>Try again</button>{/if}
            <button class="btn btn-quiet" type="button" aria-label="Dismiss {p.file.name}" onclick={() => (sending = sending.filter((s) => s.p.key !== p.key))}>Dismiss</button>
          {:else}
            <progress max="100" value={p.percent} aria-label="Sending {p.file.name}"></progress>
            <span class="hint" role="status">{p.state === 'waiting' ? 'Waiting' : p.percent < 100 ? `Sending ${p.percent}%` : 'Saving'}</span>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  {@render noteLine('files')}
  {#if files.length}{@render filesList()}{:else if !queue.length}<p class="quiet">No files.</p>{/if}
{/snippet}

<!-- a text file read in place: Markdown through the same safe reader as a description, the rest as it
     is. A file too long for that reader is shown as plain text, so nothing is left out. -->
{#snippet fileText(name: string, text: string)}
  <div class="filetext" data-testid="file-text">
    {#if isMarkdown(name) && blocks(text).length < MAX_BLOCKS}<Markdown source={text} />{:else}<pre>{text}</pre>{/if}
  </div>
{/snippet}

{#snippet filesList()}
  <ul class="rows" data-testid="attachments">
    {#each files as a (a.link)}
      <li data-attachment={a.link}>
        <!-- the server decides how a file is sent: types it can show are opened in a
             new tab (sandboxed), everything else is saved -->
        {#if a.forgotten}
          <span class="file">{a.filename}</span>
          <span class="hint" data-testid="attachment-forgotten">{forgottenText(a.forgotten.at)}</span>
        {:else if a.inline}
          <a class="file" href={blobHref(a.hash)} target="_blank" rel="noopener noreferrer" data-testid="attachment-open">{a.filename}</a>
        {:else}
          <a class="file" href={blobHref(a.hash)} download={a.filename} data-testid="attachment-download">{a.filename}</a>
        {/if}
        {#if !a.forgotten}<span class="hint">{a.inline ? 'Open' : 'Download'}, {a.mime}, {sizeText(a.size)}</span>{/if}
        {#if a.caption}<span class="hint">{a.caption}</span>{/if}
        {#if readable(a) && !a.forgotten}
          {#if marked}
            <span class="marked" data-testid="marked">Marked for Claude</span>
          {:else}
            <button class="btn" type="button" disabled={marking !== null} onclick={() => readThis(a)}>Read this for me</button>
          {/if}
        {/if}
        {#if markNote && markNote.blob === a.hash}
          <span class="hint" role="status" data-testid="mark-note" data-ok={markNote.ok}>{markNote.text}</span>
        {/if}
        {#if readsHere(a) && !a.forgotten}
          <button class="btn" type="button" aria-label="{reading?.link === a.link ? 'Hide' : 'Read'} {a.filename}" aria-expanded={reading?.link === a.link} onclick={() => void toggleRead(a)}>{reading?.link === a.link ? 'Hide' : 'Read'}</button>
        {/if}
        {#if editable}
          <button class="btn btn-quiet" type="button" aria-label="Remove {a.filename}" disabled={saving} onclick={() => void removeFile(a)}>Remove</button>
        {/if}
        {#if !a.forgotten}<FileMore name={a.filename} onforget={() => forgetting?.open(a.hash)} />{/if}
        {#if reading?.link === a.link}
          {#if reading.text !== null}{@render fileText(a.filename, reading.text)}
          {:else if reading.failed}<span class="note bad" role="alert">Could not read the file. Try again.</span>
          {:else}<span class="note" role="status">Loading</span>{/if}
        {/if}
      </li>
    {/each}
  </ul>
{/snippet}

<div class="item" class:article-page={!!item?.article} class:dropping={dropping && editable} data-testid="item-detail" {@attach dropZone(addFiles, (on) => (dropping = on))}>
  <div class="scroll">
    {#if load.phase === 'ok' && load.stale}
      <p class="note" role="status" data-testid="refresh-failed">Could not refresh. This is what was last read.</p>
    {/if}
    {#if load.phase === 'loading'}
      <h1 class="mono">{route.id ?? 'Item'}</h1>
      <p class="hint" role="status">Loading</p>
    {:else if load.phase === 'missing'}
      <h1>Not found</h1>
      <p data-testid="item-missing">
        {#if route.id}There is no item <span class="mono">{route.id}</span>.{:else}This address is not an item.{/if}
      </p>
      <p><a href={hrefFor('search')} onclick={(e) => linkClick(e, 'search')}>Search</a></p>
    {:else if load.phase === 'failed'}
      <h1 class="mono">{route.id}</h1>
      <Empty title="Cannot read this item right now" why="The server did not answer. Reload to try again." />
    {:else if item && item.article && editingArticle === item.id}
      <!-- the Codex edit view (Codex C9): text with a live preview, claims, conflicts -->
      <ArticleEdit {item} onclose={() => (editingArticle = null)} onsaved={() => void articleSaved(item.id)} />
    {:else if item && item.article}
      {#if articleNote?.id === item.id}<p class="hint" role="status" data-testid="article-saved">{articleNote.text}</p>{/if}
      <!-- a Codex article reads like a Wikipedia page (Codex C1): rail, infobox, pictures, claims, versions -->
      <Article
        article={item.article}
        id={item.id}
        title={heading}
        provenance={item.provenance}
        updated={item.updated}
        links={item.links}
        attachOrder={(item.attachments ?? []).map((a) => a.filename)}
        tailSections={[...(linkCount ? [{ id: 'h-links', label: 'Connected' }] : []), { id: 'h-history', label: 'Activity' }]}
        v={item.v}
        onchanged={() => void reload(item.id)}
        onreviewed={() => void reload(item.id)}
        version={item.v}
        pinnable
        onedit={articleEditable ? () => ((articleNote = null), (editingArticle = item.id)) : undefined}
      >
        {#snippet tail()}
          {#if item.closed}<p class="hint" data-testid="closed-chip">Closed.</p>{/if}
          {#key item.id}<NotesAbout id={item.id} />{/key}
          {#if linkCount || item.link_choices?.length}
            <section aria-labelledby="h-links">
              <h2 id="h-links">Connected</h2>
              {@render noteLine('links')}
              {#key item.id}<TicketLinks {item} editable={!!item.link_choices?.length} busy={saving} save={saveLinks} />{/key}
            </section>
          {/if}
          <section aria-labelledby="h-history">
            <h2 id="h-history">Activity</h2>
            {@render historyList()}
          </section>
        {/snippet}
      </Article>
    {:else if item}
      <!-- the header strip: one line, wrapping only in a narrow box -->
      <div class="strip">
        <span class="id mono" data-testid="item-id">{item.id}</span>
        <span class="kind">{item.kind}</span>
        {#if item.closed}<span class="kind" data-testid="closed-chip">closed</span>{/if}
        <span class="prov" data-prov={item.provenance.prov} title={PROV[item.provenance.prov].means} data-testid="item-prov">{whoText(item.provenance)}</span>
        {#if item.claim}
          <span class="claim" data-testid="claim-chip" title="Claimed: other sessions leave it alone until then">{item.claim.by} · until {clock.format(new Date(item.claim.until))}</span>
        {/if}
        <span class="end">
          {#if homeOf(item.id)}
            {@const home = homeOf(item.id)!}
            <!-- this page only shows a note or a decision: its own screen is where it is worked on -->
            <a class="btn small" data-testid="open-home" href={hrefFor(home.view, null, item.id)} onclick={(e) => linkClick(e, home.view, null, item.id)}>Open in {home.label}</a>
          {/if}
          {#if editable}
            <span class="state" data-testid="save-state" data-state={saveState.state} role="status">● {saveState.word}</span>
          {/if}
          {#if editable}
            <!-- named for what it does, and not at the far end, where a panel's close would sit (FT-2010) -->
            <button class="btn small" type="button" data-testid="close-toggle" disabled={saving} onclick={() => void toggleClosed()}>
              {item.closed ? 'Reopen' : 'Close ticket'}
            </button>
          {/if}
          <!-- the version is for saves and tests, not for reading -->
          <span hidden data-testid="item-version" data-version={item.v}></span>
          <span class="more">
            <button
              class="btn small"
              type="button"
              aria-label="More actions"
              aria-haspopup="true"
              aria-expanded={menuOpen}
              onclick={() => (menuOpen = !menuOpen)}>⋯</button
            >
            {#if menuOpen}
              <span class="menu" role="group" aria-label="More actions">
                <button class="btn btn-quiet" type="button" onclick={() => void copyLink()}>Copy link</button>
                {#if canHand}
                  <button
                    class="btn btn-quiet"
                    type="button"
                    data-testid="handoff-menu"
                    onclick={() => {
                      handOpen = true;
                      menuOpen = false;
                    }}>Hand to Claude</button
                  >
                {/if}
              </span>
            {/if}
          </span>
        </span>
      </div>
      {@render noteLine('close')}
      {#if copied}<p class="note" role="status">Link copied.</p>{/if}

      <!-- the title: click it to edit, wraps in full (never cut on the detail) -->
      {#if editable && editing && editing.name === headField}
        <div class="dtitle">{@render fieldEditor(editing)}</div>
      {:else if editable}
        <div class="dtitle">
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
          <h1 class="click" title="Click to edit" onclick={() => startEdit(headField)}>{heading}</h1>
          <!-- the keyboard's way in: hidden until it has focus -->
          <button class="btn btn-quiet focus-only" type="button" aria-label="Edit title" disabled={saving} onclick={() => startEdit(headField)}>Edit</button>
        </div>
      {:else}
        <div class="dtitle"><h1>{heading}</h1></div>
      {/if}
      {@render noteLine(headField)}

      {#if blockedBy.length || otherBlockers}
        <!-- what blocks it, worked out by the server from its open "blocks" links (FT-691) -->
        <div class="blocked" data-testid="blocked-by">
          <BlockedMark by={blockedBy.map((b) => b.id)} other={otherBlockers} />
          <span aria-hidden="true">by</span>
          <ul>
            {#each blockedBy as b (b.id)}
              <li><a href={itemHref(b.id)} onclick={(e) => openItem(e, b.id)}><span class="mono">{b.id}</span> {b.title ?? b.kind}</a></li>
            {/each}
            {#if otherBlockers}<li class="hint">{blockedBy.length ? 'and ' : ''}{otherBlockers}{blockedBy.length ? ' more' : ''} not shown here</li>{/if}
          </ul>
        </div>
      {/if}

      <p class="times" data-testid="item-times">
        Created {short.format(new Date(item.created))} · Updated {short.format(new Date(item.updated))}{#if item.parent}{@const p = item.parent}&nbsp;· part of <a
            href={itemHref(p.id)}
            onclick={(e) => openItem(e, p.id)}
            data-testid="item-parent">{p.id} {p.title ?? p.kind}</a
          >{/if}
      </p>

      {#if handOpen && canHand}
        <div class="hand"><HandOff id={item.id} opened /></div>
      {/if}

      {#if item.proposal}
        {#key item.id}
          <ProposalCard proposal={item.proposal} ondone={() => reload(item.id)} />
        {/key}
      {/if}

      {#if item.replaces_live}
        <StillLive of={item.id} replaces={item.replaces_live} />
      {/if}

      {#if item.retire}
        {#key item.id}
          <RetireCard id={item.id} retiring={item.retire} ondone={() => reload(item.id)} />
        {/key}
      {/if}

      {#if doneHere}
        <section class="qcard answered" aria-labelledby="h-q" data-testid="question-card" data-state="answered">
          <h2 id="h-q">Question · answered</h2>
          <p class="gave" data-testid="answer-given"><b class="words">{doneHere.choice}</b></p>
          <p class="by" role="status" data-testid="answer-note">Answered by you, with your passkey.</p>
        </section>
      {:else if asking}
        <section class="qcard" aria-labelledby="h-q" data-testid="question-card" tabindex="-1" bind:this={answerCard}>
          <h2 id="h-q">Question · your answer needed</h2>
          {#if choiceList.length}
            <ol class="choices">
              {#each choiceList as c, i (i)}
                <li class="choice" class:picked={pickedI === i} data-testid="choice" data-picked={pickedI === i ? 'true' : 'false'}>
                  <span>{String.fromCharCode(65 + (i % 26))}. {c}</span>
                  <button
                    class="pick"
                    type="button"
                    aria-pressed={pickedI === i}
                    disabled={answering}
                    onclick={() => {
                      if (item) choicePick = { id: item.id, i };
                      answerNote = null;
                    }}>{pickedI === i ? 'Picked' : 'Pick →'}</button
                  >
                </li>
              {/each}
            </ol>
            <button
              class="pick other"
              type="button"
              aria-pressed={ownOpen}
              disabled={answering}
              onclick={() => {
                if (item) choicePick = { id: item.id, i: -1 };
                answerNote = null;
              }}>Something else…</button
            >
          {/if}
          {#if recommend}
            <p class="rec" data-testid="recommendation"><b>AI recommends</b> · {@render plain(recommend, fieldText(recommend))}</p>
          {/if}
          {#if ownOpen}
            <label class="sr-only" for="own-answer">Your answer in your own words</label>
            <textarea
              id="own-answer"
              rows="3"
              maxlength={MAX_ANSWER}
              placeholder="Your answer, in your own words"
              autocapitalize="sentences"
              disabled={answering}
              value={ownText}
              oninput={(ev) => {
                if (item) ownWords[item.id] = ev.currentTarget.value;
                answerNote = null;
              }}></textarea>
          {/if}
          {#if answerText !== null}
            <p class="your" data-testid="your-pick">Your answer: <b class="words">{answerText}</b></p>
          {:else if choiceList.length && !ownOpen}
            <p class="your hint" data-testid="your-pick">Pick an answer first.</p>
          {/if}
          <!-- answering a question is owner-only (RL-56): one passkey check for exactly this answer -->
          <button
            class="passkey"
            type="button"
            disabled={answerText === null || answering}
            title={answerText === null ? (ownOpen ? 'Write an answer first' : 'Pick an answer first') : undefined}
            onclick={() => void answerWithPasskey()}
            data-testid="answer-passkey">{answering ? 'Waiting for your passkey…' : 'Answer with Face ID / Touch ID'}</button
          >
          {#if qNote}
            <p class="note" class:bad={qNote.state === 'failed'} role={qNote.state === 'failed' ? 'alert' : 'status'} data-testid="answer-note" data-state={qNote.state}>{qNote.text}</p>
          {/if}
        </section>
      {/if}

      <!-- words he wrote for a question that was closed or changed before they were sent: never lost -->
      {#if !asking && !doneHere && ownText}
        <section class="qcard" aria-label="Your words" data-testid="unsent-words">
          <h2>{FATE[wordsFate]}</h2>
          {#if qNote && wordsFate !== 'recorded'}<p class="note bad" role="alert">{qNote.text}</p>{/if}
          <textarea aria-label="The words you wrote" rows="3" readonly value={ownText}></textarea>
        </section>
      {/if}

      {#if item.asset}
        {#key item.id}<AssetPanel {item} {defs} onchanged={() => reload(item!.id)} />{/key}
      {/if}

      {#if !editable && isRecord(item.kind) && props.length}
        <RecordFacts {item} fields={props} />
      {:else if editable || props.length}
        <section aria-label="Fields" class="props" data-testid="fields">
          {#if editable}
            <!-- the kind, as a word, with the kinds a ticket can become (FT-664) -->
            <div class="prop" class:wide={editing?.name === 'kind'} data-testid="kind-cell">
              <span class="k">Kind</span>
              {#if editing && editing.name === 'kind'}
                <div class="v editing">{@render fieldEditor(editing)}</div>
              {:else}
                <button class="v pv" type="button" aria-label="Edit Kind" disabled={saving || kindChoices.length < 2} onclick={() => startEdit('kind')}>
                  <span data-field="kind" data-code={item.kind}>{word('kind', item.kind)}</span>
                  {#if kindChoices.length > 1}<span class="caret" aria-hidden="true">▾</span>{/if}
                </button>
              {/if}
              {@render noteLine('kind')}
            </div>
          {/if}
          {#each props as f (f.name)}
            <div class="prop" class:wide={wide(f) || editing?.name === f.name}>
              <span class="k">{label(f.name)}{#if wide(f)}{@render guessBadge(f)}{/if}</span>
              {#if editing && editing.name === f.name}
                <div class="v editing">{@render fieldEditor(editing)}</div>
              {:else if f.name === 'tags' && names.includes('tags') && Array.isArray(f.value)}
                <!-- tags as chips (FT-673): ✕ removes one, the box adds on Enter or a comma -->
                <div class="v block">
                  {#key item.id}
                    <TagChips tags={tagList(f)} prov={f.prov} disabled={saving} onchange={(next) => void saveTags(next)} />
                  {/key}
                </div>
              {:else if names.includes(f.name) && !wide(f)}
                <button class="v pv" type="button" aria-label="Edit {label(f.name)}" disabled={saving} onclick={() => startEdit(f.name)}>
                  {@render value(f)}
                  {#if f.name === 'status' || f.name === 'priority'}<span class="caret" aria-hidden="true">▾</span>{/if}
                </button>
              {:else if wide(f) && (f.type === 'markdown' || f.type === 'checklist')}
                <div class="v block" class:md={f.type === 'markdown'} data-field={f.name} data-prov={f.prov ?? undefined}>
                  {#if f.type === 'markdown'}{@render markdown(f)}{:else}{@render checklist(f)}{/if}
                </div>
                {#if names.includes(f.name)}
                  <button class="btn btn-quiet small" type="button" aria-label="Edit {label(f.name)}" disabled={saving} onclick={() => startEdit(f.name)}>Edit</button>
                {/if}
              {:else}
                <div class="v block">{@render value(f)}</div>
                {#if names.includes(f.name)}
                  <button class="btn btn-quiet small" type="button" aria-label="Edit {label(f.name)}" disabled={saving} onclick={() => startEdit(f.name)}>Edit</button>
                {/if}
              {/if}
              {@render noteLine(f.name)}
            </div>
          {/each}
          {#if editing && editing.name !== headField && editing.name !== 'body' && unset.includes(editing.name)}
            <div class="prop wide">
              <span class="k">{label(editing.name)}</span>
              <div class="v editing">{@render fieldEditor(editing)}</div>
              {@render noteLine(editing.name)}
            </div>
          {/if}
          {#if unset.some((n) => n !== editing?.name)}
            <div class="addcell" data-testid="add-fields">
              <button class="addf" type="button" aria-expanded={addOpen} disabled={saving} onclick={() => (addOpen = !addOpen)}>＋ Add field</button>
              {#if addOpen}
                <span class="addlist" role="group" aria-label="Fields to add" data-testid="add-menu">
                  {#each unset.filter((n) => n !== editing?.name) as n (n)}
                    <button
                      class="addopt"
                      type="button"
                      aria-label="Add {label(n)}"
                      disabled={saving}
                      onclick={() => {
                        addOpen = false;
                        startEdit(n);
                      }}>{label(n)}</button
                    >
                  {/each}
                </span>
              {/if}
            </div>
          {/if}
        </section>
      {/if}
      {#if guesses > 0}
        <p class="hint" data-testid="guess-note">
          A dotted underline is an AI guess or a value whose writer is not known, not confirmed. Accept or reject guesses in
          <a href="/review">Review</a>.
        </p>
      {/if}

      <!-- the description, in its own box; on a ticket it is always there, empty or not (FT-663) -->
      {#if desc || editable}
        <section class="desc" aria-labelledby="h-desc" data-testid="description">
          <div class="sect">
            <h2 id="h-desc">Description</h2>
            {#if desc}{@render guessBadge(desc)}{/if}
            {#if editable && desc && editing?.name !== 'body'}
              <button class="link" type="button" aria-label="Edit description" disabled={saving} onclick={() => startEdit('body')}>Edit</button>
            {/if}
          </div>
          {#if editing && editing.name === 'body'}
            {@render fieldEditor(editing)}
          {:else if desc}
            <div class="mdbox" data-field="body" data-prov={desc.prov ?? undefined}>{@render markdown(desc)}</div>
          {:else}
            <button class="adddesc" type="button" disabled={saving} onclick={() => startEdit('body')}>Add a description</button>
          {/if}
          {@render noteLine('body')}
        </section>
      {/if}

      <!-- the notes about this item, in their own section (FT-865); a note's own page has none -->
      {#if item.kind !== 'note'}
        {#key item.id}<NotesAbout id={item.id} />{/key}
      {/if}

      {#if epic && item.children.length}
        <EpicChildren list={item.children} counts={item.child_count} />
      {/if}

      <div class="tabs" role="tablist" aria-label="Ticket sections" tabindex="-1" onkeydown={tabKeys}>
        <button id="tab-activity" role="tab" type="button" aria-selected={tab === 'activity'} aria-controls="panel" tabindex={tab === 'activity' ? 0 : -1} onclick={() => pickTab('activity')}
          >Activity <span class="n">{activity.length}</span></button
        >
        <button id="tab-links" role="tab" type="button" aria-selected={tab === 'links'} aria-controls="panel" tabindex={tab === 'links' ? 0 : -1} onclick={() => pickTab('links')}
          >Links <span class="n">{linkCount - mentionCount}{mentionCount ? ` + ${mentionCount} mentions` : ''}</span></button
        >
        <button id="tab-files" role="tab" type="button" aria-selected={tab === 'files'} aria-controls="panel" tabindex={tab === 'files' ? 0 : -1} onclick={() => pickTab('files')}
          >Files <span class="n">{files.length}</span></button
        >
        <button id="tab-history" role="tab" type="button" aria-selected={tab === 'history'} aria-controls="panel" tabindex={tab === 'history' ? 0 : -1} onclick={() => pickTab('history')}
          >History <span class="n">{trail.length}</span></button
        >
      </div>
      <div id="panel" class="panel" role="tabpanel" aria-labelledby="tab-{tab}" data-tab={tab}>
        {#if tab === 'activity'}
          {#if activity.length === 0}
            <p class="quiet">No comments yet.</p>
          {:else}
            <ol class="act">
              {#each rows as r, i (i)}
                {#if 'run' in r}
                  {@const open = isOpen(r, i === rows.length - 1)}
                  <li class="run" data-testid="agent-run" data-by={r.by}>
                    <button
                      type="button"
                      class="run-line"
                      aria-expanded={open}
                      aria-controls="run-{i}"
                      onclick={() => (runOpen[r.key] = !open)}
                    >
                      <span class="tri" aria-hidden="true">{open ? '▾' : '▸'}</span>
                      <b>{r.by}</b> · {r.run.length} updates · {runSpan(r.run)}
                      <span class="show">{open ? 'Hide' : 'Show'}</span>
                    </button>
                    {#if open}
                      <ol class="act" id="run-{i}">
                        {#each r.run as a, k (k)}{@render actEntry(a)}{/each}
                      </ol>
                    {/if}
                  </li>
                {:else}
                  {@render actEntry(r.a)}
                {/if}
              {/each}
            </ol>
          {/if}
        {:else if tab === 'links'}
          {@render noteLine('links')}
          <!-- what is half filled in belongs to its ticket -->
          {#key item.id}<TicketLinks {item} hideChildren={epic} editable={editable || !!item.asset} busy={saving} save={saveLinks} />{/key}
        {:else if tab === 'files'}
          {@render filesTab()}
        {:else}
          {@render historyList()}
        {/if}
      </div>
    {/if}
  </div>

  {#if item && !item.article}
    {#key item.id}<ForgetFile bind:this={forgetting} onchanged={() => void reload(item.id)} />{/key}
  {/if}

  {#if item && !item.article && (editable || item.asset)}
    <!-- the comment box, pinned to the bottom of the box this page sits in -->
    <form class="composer" onsubmit={sendComment}>
      {@render noteLine('comment')}
      <div class="crow">
        <label class="sr-only" for="new-comment">Add a comment</label>
        <textarea id="new-comment" bind:value={commentDraft} rows="1" autocapitalize="sentences" placeholder="Add a comment…" onkeydown={commentKeys}></textarea>
        <button class="btn btn-primary" type="submit" disabled={!commentDraft.trim() || saving}>
          {note?.where === 'comment' && saving ? 'Adding' : 'Comment'}
        </button>
      </div>
    </form>
  {/if}
</div>


<style>
  /* the whole detail fills the box it is put in (the full page, or the right
     pane of the desktop split) and scrolls inside it; the comment box stays
     at the bottom. Width rules follow the box (container queries), never the
     window, so the same page works in a 600 px pane and on a phone. */
  .item {
    container-type: inline-size;
    display: flex;
    flex-direction: column;
    flex: 1;
    height: 100%;
    min-height: 0;
    min-width: 0;
  }

  /* as the full page (directly in the shell's main area), the detail is at
     least the height left under the top bar, so the comment box sits at the
     bottom of the screen; in a pane it simply fills the pane */
  :global(main.content) > .item {
    max-width: 56rem;
    min-height: calc(100dvh - var(--safe-t) - var(--top-h) - var(--sp-3) - var(--sp-5) - var(--safe-b));
  }

  /* a Codex article has a rail and an infobox beside its text: it gets the
     reader's own width (Article.svelte caps it) */
  :global(main.content) > .item.article-page {
    max-width: none;
  }

  @media (min-width: 870px) {
    :global(main.content) > .item {
      min-height: calc(100dvh - var(--safe-t) - var(--top-h) - var(--sp-5) - var(--sp-6));
    }
  }

  .item.dropping {
    outline: 2px dashed var(--live);
    outline-offset: -2px;
  }

  .scroll {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    padding-bottom: var(--sp-4);
  }

  /* nothing in the column shrinks when the content is taller than the box: a
     part that scrolls sideways (the tab row) would otherwise be squeezed to
     nothing on a long Links tab (FT-663) */
  .scroll > * {
    flex-shrink: 0;
  }

  h1 {
    overflow-wrap: anywhere;
  }

  .mono {
    font-family: var(--font-mono);
  }

  .id {
    color: var(--live);
  }

  .hint,
  .quiet {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .hint.over {
    color: var(--down);
  }

  /* ---- header strip ---- */
  .strip {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2) var(--sp-3);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .strip .id {
    font-weight: 600;
    font-size: var(--fs-m);
  }

  .kind,
  .claim {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    border: 1px solid var(--line-strong);
    border-radius: 5px;
    padding: 1px 7px;
    color: var(--text);
  }

  .claim {
    color: var(--live);
    border-color: var(--live);
  }

  .area {
    color: var(--text-faint);
    font-size: 0.9em;
  }

  .end {
    margin-left: auto;
    display: flex;
    align-items: center;
    gap: var(--sp-2) var(--sp-3);
  }

  .state {
    font-size: var(--fs-s);
    color: var(--up);
  }

  .state[data-state='saving'],
  .state[data-state='editing'] {
    color: var(--text-dim);
  }

  .state[data-state='failed'] {
    color: var(--down);
  }


  /* buttons are sized to their words with a little padding (FT-662); a
     finger (a coarse pointer or a phone-sized window) gets 44 px, below */
  .item :global(.btn) {
    min-height: 30px;
    padding: 0 var(--sp-3);
    font-weight: 500;
    font-size: var(--fs-s);
  }

  .more {
    position: relative;
  }

  .menu {
    position: absolute;
    z-index: 20;
    right: 0;
    top: calc(100% + 4px);
    display: flex;
    flex-direction: column;
    min-width: 12rem;
    padding: var(--sp-1);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--glass-solid);
  }

  .menu .btn {
    justify-content: flex-start;
    color: var(--text);
    font-weight: 500;
  }

  /* the quiet mark: dim text, a hairline; nothing louder than that */
  .prov {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  /* ---- title and dates ---- */
  .dtitle {
    display: flex;
    align-items: flex-start;
    gap: var(--sp-2);
    margin-top: var(--sp-1);
  }

  .dtitle h1 {
    flex: 1;
    min-width: 0;
    margin: 0 0 0 -4px;
    padding: 2px 4px;
    font-size: 1.375rem;
    line-height: 1.3;
    border-radius: 6px;
  }

  .dtitle h1.click {
    cursor: text;
  }

  .dtitle h1.click:hover {
    background: rgb(255 255 255 / 0.04);
  }

  .focus-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }

  .focus-only:focus-visible {
    position: static;
    width: auto;
    height: auto;
    clip-path: none;
  }

  .blocked {
    display: flex;
    align-items: baseline;
    gap: var(--sp-2);
    font-size: var(--fs-s);
  }

  .blocked ul {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: 2px var(--sp-4);
    min-width: 0;
  }

  .blocked li {
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .blocked a {
    display: block;
    color: var(--live);
    text-decoration: none;
  }

  .blocked a:hover {
    text-decoration: underline;
  }

  .times {
    margin: 0;
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    color: var(--text-faint);
    overflow-wrap: anywhere;
  }

  .times a {
    color: var(--live);
    text-decoration: none;
  }

  .times a:hover {
    text-decoration: underline;
  }

  /* ---- a question waiting for Flynn ---- */
  .qcard {
    display: flex;
    flex-direction: column;
    gap: 6px;
    border: 1px solid color-mix(in srgb, var(--needs) 40%, transparent);
    background: var(--needs-soft);
    border-radius: 10px;
    padding: var(--sp-3) 14px;
  }

  .qcard h2 {
    margin: 0 0 2px;
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    font-weight: 600;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--needs);
  }

  .choices {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .choice {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    border: 1px solid var(--line);
    background: color-mix(in srgb, var(--ink) 60%, transparent);
    border-radius: 8px;
    padding: var(--sp-2) 10px;
    overflow-wrap: anywhere;
  }

  .pick {
    margin-left: auto;
    flex: none;
    min-height: 32px;
    border: 0;
    background: none;
    color: var(--live);
    font-size: var(--fs-s);
  }

  .pick:disabled,
  .passkey:disabled {
    cursor: not-allowed;
    opacity: 0.8;
  }

  .choice.picked {
    border-color: var(--live);
    background: color-mix(in srgb, var(--live) 14%, transparent);
  }

  .choice.picked .pick {
    font-weight: 600;
  }

  .your {
    margin: 2px 0;
    font-size: var(--fs-s);
  }

  .words {
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .pick.other {
    align-self: flex-start;
    margin-left: 0;
  }

  .qcard textarea {
    width: 100%;
    box-sizing: border-box;
  }

  .your.hint {
    color: var(--text-dim);
  }

  .gave {
    margin: 0;
    overflow-wrap: anywhere;
  }

  .by {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .rec {
    margin: 2px 0 4px;
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .rec b {
    color: var(--live);
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    text-transform: uppercase;
  }

  .passkey {
    min-height: 44px;
    border: 0;
    border-radius: 8px;
    background: var(--needs);
    color: var(--on-live);
    font-weight: 600;
  }

  /* ---- the fields that are set ---- */
  .props {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--sp-2);
  }

  .prop {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-1) 10px;
    min-height: 44px;
    min-width: 0;
    padding: var(--sp-2) var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
  }

  .prop.wide {
    grid-column: 1 / -1;
  }

  .k {
    flex: none;
    width: 5.5rem;
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .v {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    overflow-wrap: anywhere;
  }

  .v.block {
    display: block;
    white-space: pre-wrap;
  }

  .v.block.md,
  .v.editing {
    white-space: normal;
  }

  .v.editing {
    flex-basis: 100%;
  }

  .pv {
    min-height: 32px;
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }

  .pv:hover .caret {
    color: var(--live);
  }

  .caret {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .st {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    font-weight: 500;
    border: 1px solid var(--line-strong);
    border-radius: 5px;
    padding: 1px 6px;
  }

  .st[data-tone='backlog'],
  .st[data-tone='canceled'] {
    color: var(--text-faint);
  }

  .st[data-tone='active'] {
    color: var(--live);
    border-color: color-mix(in srgb, var(--live) 45%, transparent);
  }

  .st[data-tone='waiting'] {
    color: var(--needs);
    border-color: color-mix(in srgb, var(--needs) 45%, transparent);
  }

  .st[data-tone='done'] {
    color: var(--up);
    border-color: color-mix(in srgb, var(--up) 40%, transparent);
  }

  .pr {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--text-dim);
  }

  .pr::before {
    content: '';
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: currentColor;
  }

  .pr[data-tone='urgent'] {
    color: var(--down);
  }

  .pr[data-tone='high'] {
    color: var(--needs);
  }

  .pr[data-tone='low'],
  .pr[data-tone='none'] {
    color: var(--text-faint);
  }

  .due {
    color: var(--needs);
  }

  .tags {
    display: inline-flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .tag {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    background: var(--ink-3);
    border: 1px solid var(--line);
    border-radius: 5px;
    padding: 1px 7px;
  }

  /* an AI guess: a dotted underline on the value itself, nothing louder */
  .guess {
    text-decoration: underline dotted;
    text-underline-offset: 3px;
    text-decoration-thickness: 1px;
  }

  .addcell {
    position: relative;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: flex-end;
    gap: var(--sp-1);
    min-height: 44px;
    grid-column: -2 / -1;
  }

  .addf {
    min-height: 32px;
    padding: 3px 9px;
    border: 1px dashed var(--line-strong);
    border-radius: 7px;
    background: none;
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .addf:hover {
    color: var(--live);
    border-color: var(--live);
  }

  /* the fields to add: a small menu under the button that reads as choices */
  .addlist {
    position: absolute;
    z-index: 20;
    top: calc(100% - 4px);
    right: 0;
    display: flex;
    flex-direction: column;
    min-width: 11rem;
    padding: var(--sp-1);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    background: var(--glass-solid);
    box-shadow: 0 8px 24px rgb(0 0 0 / 0.35);
  }

  .addopt {
    min-height: 32px;
    padding: 0 10px;
    border: 0;
    border-radius: 6px;
    background: none;
    color: var(--text);
    font: inherit;
    font-size: var(--fs-s);
    text-align: left;
  }

  .addopt:hover,
  .addopt:focus-visible {
    background: var(--ink-3);
    color: var(--live);
  }

  /* ---- description ---- */
  /* the description sits in a card like the field grid's (FT-663) */
  .desc {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: var(--sp-2) var(--sp-3) var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
  }

  .adddesc {
    align-self: flex-start;
    min-height: 32px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--text-dim);
    font: inherit;
    font-size: var(--fs-s);
    cursor: text;
  }

  .adddesc:hover {
    color: var(--live);
  }

  .sect {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
  }

  /* an unconfirmed long value: one quiet badge by its heading or label (FT-673) */
  .badge {
    display: inline-block;
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    font-weight: 500;
    color: var(--needs);
    border: 1px dotted color-mix(in srgb, var(--needs) 60%, transparent);
    border-radius: 5px;
    padding: 0 5px;
    white-space: nowrap;
  }
  .k .badge {
    /* on a line of its own under the label */
    display: block;
    width: max-content;
    margin-top: 2px;
  }

  /* the badge is wider than the label column: that column grows to hold it, the value gets the rest (FT-693) */
  .k:has(.badge) {
    width: auto;
    min-width: 5.5rem;
    max-width: 9rem;
    overflow-wrap: anywhere;
  }

  .sect h2 {
    margin: 0;
    font-size: var(--fs-m);
    font-weight: 600;
  }

  .link {
    margin-left: auto;
    min-height: 32px;
    border: 0;
    background: none;
    color: var(--live);
    font-size: var(--fs-s);
  }

  .mdbox {
    overflow-wrap: anywhere;
  }

  /* ---- tabs ---- */
  .tabs {
    display: flex;
    gap: 18px;
    border-bottom: 1px solid var(--line);
    overflow-x: auto;
  }

  .tabs button {
    min-height: 40px;
    padding: 0;
    border: 0;
    border-bottom: 2px solid transparent;
    background: none;
    color: var(--text-dim);
    font: inherit;
    font-size: var(--fs-s);
    white-space: nowrap;
  }

  .tabs button[aria-selected='true'] {
    color: var(--live);
    border-bottom-color: var(--live);
  }

  .n {
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }

  .panel {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .act {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .cm {
    padding: 9px var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
  }

  .cm.owner {
    border-color: color-mix(in srgb, var(--up) 35%, transparent);
    background: color-mix(in srgb, var(--up) 6%, var(--ink-2));
  }

  .cm .h {
    font-size: var(--fs-xs);
    color: var(--text-dim);
    margin-bottom: 3px;
  }

  .cm .h b {
    color: var(--text);
    font-weight: 600;
  }

  .cm.owner .h b {
    color: var(--up);
  }

  .checks {
    margin: 0;
    padding: 0;
    list-style: none;
    overflow-wrap: anywhere;
  }

  .run-line {
    display: flex;
    align-items: center;
    gap: var(--sp-2);
    width: 100%;
    padding: 8px var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: transparent;
    color: var(--text-dim);
    font: inherit;
    font-size: var(--fs-xs);
    text-align: left;
    cursor: pointer;
  }

  .run-line b {
    color: var(--text);
    font-weight: 500;
  }

  .run-line .show {
    margin-left: auto;
  }

  .run > .act {
    margin-top: var(--sp-2);
    padding-left: var(--sp-3);
    border-left: 1px solid var(--line);
  }

  .change {
    padding-left: var(--sp-3);
    font-size: var(--fs-xs);
    color: var(--text-faint);
  }

  /* ---- the comment box ---- */
  .composer {
    position: sticky;
    bottom: 0;
    z-index: 5;
    flex: none;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    padding: 10px 0 calc(10px + var(--safe-b));
    border-top: 1px solid var(--line);
    background: color-mix(in srgb, var(--ink) 94%, transparent);
  }

  .crow {
    display: flex;
    align-items: flex-end;
    gap: var(--sp-2);
  }

  .crow textarea {
    flex: 1;
    min-width: 0;
    min-height: 36px;
    max-height: 10rem;
    field-sizing: content;
    box-sizing: border-box;
    padding: 7px var(--sp-3);
    /* 16 px at least: a phone does not zoom into a field it can read */
    font-size: max(16px, 1em);
    font-family: inherit;
    line-height: 1.4;
    color: inherit;
    background: var(--ink-2);
    border: 1px solid var(--line-strong);
    border-radius: 8px;
    resize: none;
  }

  /* ---- editors and save lines ---- */
  .editor {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    width: 100%;
  }

  .editor input,
  .editor select,
  .editor textarea {
    width: 100%;
    box-sizing: border-box;
    min-height: 36px;
    padding: 6px var(--sp-3);
    /* 16 px at least: a phone does not zoom into a field it can read */
    font-size: max(16px, 1em);
    color: inherit;
    background: var(--ink-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
  }

  .confirm {
    margin: 0;
    font-size: var(--fs-s);
  }

  .editor textarea {
    resize: vertical;
    min-height: 96px;
    line-height: 1.5;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .note {
    margin: 0;
    color: var(--text-dim);
    font-size: var(--fs-s);
    flex-basis: 100%;
  }

  .note.bad {
    color: var(--down);
  }

  /* ---- lists in the tabs (and the article page) ---- */
  .rows,
  .history {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
  }

  .rows li {
    min-height: 44px;
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  /* one field's change in a history row, each on its own line (FT-673) */
  .chg {
    display: block;
    overflow-wrap: anywhere;
  }

  .file {
    overflow-wrap: anywhere;
  }

  .addrow {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  progress {
    flex: 1 1 6rem;
    min-width: 0;
    max-width: 16rem;
    accent-color: var(--live);
  }

  /* a file read in place: its own box under the row, as wide as the pane and no wider */
  .filetext {
    flex: 1 0 100%;
    min-width: 0;
    max-width: 100%;
    padding: var(--sp-3);
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    background: var(--ink-2);
  }

  .filetext > pre {
    margin: 0;
    font-family: var(--font-mono);
    font-size: var(--fs-s);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }

  .marked {
    color: var(--text-dim);
    font-size: var(--fs-s);
  }

  .history li {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--sp-1) var(--sp-3);
    padding-bottom: var(--sp-2);
    border-bottom: 1px solid var(--line);
  }

  .history .prov {
    border-bottom: 1px dotted var(--line-strong);
  }

  .why {
    flex-basis: 100%;
    color: var(--text-dim);
    font-size: var(--fs-s);
    overflow-wrap: anywhere;
  }

  /* a narrow box (a phone, a slim pane): one column of fields */
  @container (max-width: 560px) {
    .props {
      grid-template-columns: 1fr;
    }

    .addcell {
      grid-column: 1 / -1;
    }

    .dtitle h1 {
      font-size: 1.1875rem;
    }

    .prop {
      min-height: 48px;
    }
  }

  @media (pointer: coarse), (max-width: 600px) {
    /* each blocker is a finger target */
    .blocked a {
      min-height: 44px;
      padding: 10px 0;
      box-sizing: border-box;
    }

    .item :global(.btn),
    .pv,
    .pick,
    .link,
    .addf,
    .addopt,
    .adddesc,
    .editor input,
    .editor select,
    .crow textarea {
      min-height: 44px;
    }
  }
</style>
