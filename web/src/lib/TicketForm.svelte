<script lang="ts">
  // The full New ticket form (FT-670). On a desktop it fills the Tickets
  // screen's right pane (views/Views.svelte); on a phone it sits in the New
  // ticket sheet (lib/NewTicket.svelte). Every field a ticket takes at
  // creation: Subject (required, 80 characters), Kind (every ticket kind, each
  // with its icon), Status (the kind's own, as words; its first is the
  // default), Priority, Category (grouped by area, as the list's Area filter),
  // Tags, Parent epic (an open epic, found by words), Due date, Waiting on
  // (needed while the status is a waiting one) and Description (markdown).
  // Blocked by (FT-691) picks the open tickets that must be finished first; the
  // ticket and its links are one plan and one apply, so all of it is made or none.
  // Create sends that through the command route (plan, then apply that
  // plan; lib/tickets.ts planTicket, sendTicket). Cancel (and Escape in the pane) asks
  // first when something was typed, and so does leaving the page.
  //
  // When no clear answer comes back, the ticket may have been made (FT-694):
  // the form says so and keeps that try, and Create sends the very same try
  // again, which can never make a second ticket. If the form says something
  // else by then, or the server no longer knows the try, the person chooses.
  //
  // New category (FT-685) opens a small box under the Category list; the one
  // made is picked for this ticket and everything typed stays.
  //
  // Files (FT-676) are picked or dropped here and sent on Create, after the
  // ticket is made. One that fails never undoes the ticket or makes it again:
  // the ticket's own page opens on its Files tab with that file, why it was
  // not added, and a way to try again (lib/upload.ts).
  import { onMount, tick } from 'svelte';
  import KindIcon, { TICKET_KINDS, kindWord } from './KindIcon.svelte';
  import AddCategory from './AddCategory.svelte';
  import { ApiFailure, Unconfirmed } from './api';
  import { explain } from './bulk';
  import { categories, liveCodes, loadCategories } from './categories.svelte';
  import { MAX_SUBJECT } from './captureKeys.svelte';
  import { matchEpics, openEpics } from './epics';
  import ItemSearch from './ItemSearch.svelte';
  import { syncIndex, type IndexItem } from './localIndex.svelte';
  import { hrefFor, linkClick } from './router.svelte';
  import { sizeText } from './item';
  import { MAX_TAGS, PRIORITIES, areaGroups, contentOf, isOpen, isTicket, leaveQuestion, planTicket, PlanGone, present, sendTicket, statusGroup, statusWord, statusesOf, tagSlugs, type Attempt, type NewTicket } from './tickets';
  import { addAll, dropZone, holdFor, MAX_FILE_MB, pick, type Picked } from './upload';

  let {
    items,
    labels = new Map(),
    pane = false,
    dirty = $bindable(false),
    maybeMade = $bindable(''),
    oncancel,
    oncreated,
  }: {
    /** The rows on this device: the categories and the open epics to offer come from them. */
    items: IndexItem[];
    /** The words for a category code; a code with none shows as itself. */
    labels?: ReadonlyMap<string, string>;
    /** Drawn in the desktop pane: its own heading, Cancel, and Escape cancels. */
    pane?: boolean;
    /** Something was typed or picked (the parent guards its own ways out with it). */
    dirty?: boolean;
    /** The subject of a ticket that may have been made, with no clear answer yet ('' for none): leaving says so. */
    maybeMade?: string;
    /** Leave the form (already confirmed when something was typed). */
    oncancel: () => void;
    oncreated: (id: string) => void;
  } = $props();

  const uid = $props.id();
  const MAX_WAITING = 80;

  let subject = $state('');
  let kind = $state('task');
  let status = $state(statusesOf('task')[0] ?? '');
  let priority = $state('');
  let category = $state('');
  let tagText = $state('');
  let parent = $state('');
  let epicWords = $state('');
  /** The tickets picked as blocking this one, as they were when picked. */
  let blockers = $state.raw<IndexItem[]>([]);
  let due = $state('');
  let waitingOn = $state('');
  let body = $state('');
  let picked = $state<Picked[]>([]);
  let fileBox = $state<HTMLInputElement>();
  let dropping = $state(false);
  let busy = $state(false);
  /** The ticket is made (Create must never run again), but its id is not known. */
  let made = $state(false);
  let error = $state('');
  /** A try whose outcome is not known, kept to be sent again as it was. */
  let attempt = $state.raw<Attempt | null>(null);
  /** The subject of the try that is on its way to the server now. */
  let sending = $state('');
  /** The server does not know that try any more, so sending it again tells nothing. */
  let lost = $state(false);
  /** Tickets with the same subject that were there before that try. */
  let before: readonly string[] = [];
  /** The first try did make a ticket, but the form has been changed since: its id. */
  let firstMade = $state('');
  let subjectBox = $state<HTMLInputElement>();

  const statuses = $derived(statusesOf(kind));
  const tags = $derived(tagSlugs(tagText));
  const waiting = $derived(statusGroup(kind, status) === 'waiting');
  const subjectOk = $derived(subject.trim() !== '' && subject.trim().length <= MAX_SUBJECT);
  const waitingOk = $derived(!waiting || waitingOn.trim() !== '');
  const tagsOk = $derived(tags.length <= MAX_TAGS);
  /** The open tickets on this device: what can block a new one. */
  const openTickets = $derived(items.filter((i) => isTicket(i) && isOpen(i)));
  /** Picked tickets that were closed (or removed) since: they block nothing, and the server refuses them. */
  const shut = $derived(blockers.filter((b) => !openTickets.some((i) => i.id === b.id)).map((b) => b.id));
  const complete = $derived(subjectOk && waitingOk && tagsOk && shut.length === 0 && !busy && !made);
  const ticket = $derived<NewTicket>({
    subject,
    kind,
    status,
    category,
    priority,
    tags,
    parent,
    blocked_by: blockers.map((b) => b.id),
    due,
    waiting_on: waiting || waitingOn.trim() !== '' ? waitingOn : '',
    body,
  });
  const changed = $derived(attempt !== null && attempt.content !== contentOf(ticket));
  /** Create cannot tell what is meant: the buttons beside the message ask. */
  const choosing = $derived(attempt !== null && (changed || lost || shut.length > 0));
  const ready = $derived(complete && !choosing);
  /** Tickets with that subject that came since the try. */
  const maybe = $derived(attempt && lost ? items.filter((i) => isTicket(i) && i.title === attempt?.subject && !before.includes(i.id)) : []);
  /** What still stops Create, in words. */
  const missing = $derived(
    [
      subjectOk ? '' : 'a subject',
      waitingOk ? '' : 'what it is waiting on',
      tagsOk ? '' : `at most ${MAX_TAGS} tags`,
      shut.length === 0 ? '' : `${shut.join(', ')} taken off Blocked by`,
    ].filter((s) => s !== ''),
  );

  $effect(() => {
    maybeMade = sending || (attempt?.subject ?? '');
  });

  $effect(() => {
    dirty =
      attempt !== null ||
      subject.trim() !== '' ||
      kind !== 'task' ||
      status !== (statusesOf(kind)[0] ?? '') ||
      priority !== '' ||
      category !== '' ||
      tagText.trim() !== '' ||
      parent !== '' ||
      blockers.length > 0 ||
      due !== '' ||
      waitingOn.trim() !== '' ||
      body.trim() !== '' ||
      picked.length > 0;
  });

  /** Every category that is not hidden (with no list from the server, those in use on this device), grouped by area like the list's Area filter. */
  const areas = $derived(areaGroups(liveCodes(categories.list) ?? present(items, 'category'), items, labels as Map<string, string>, false));
  /** The New category box is open in the form (FT-685); what was typed stays. */
  let adding = $state(false);

  /** A category just made here is the ticket's. */
  async function added(code: string) {
    adding = false;
    // its option is drawn first: a select cannot hold a value it has no option for
    await tick();
    category = code;
  }
  const epics = $derived(openEpics(items));
  const epicChoices = $derived(matchEpics(epics, epicWords, parent));

  const word = (s: string) => {
    const w = statusWord(s);
    return w.charAt(0).toUpperCase() + w.slice(1);
  };

  function pickKind(k: string) {
    kind = k;
    // a status the new kind does not have goes back to its default
    if (!statusesOf(k).includes(status)) status = statusesOf(k)[0] ?? '';
  }

  function addFiles(files: File[]) {
    if (!busy && !made) picked.push(...files.map(pick));
  }

  /** To the Categories page: that leaves the form, so it asks first like Cancel. */
  function toCategories(e: MouseEvent) {
    if (dirty && !made && !confirm(leaveQuestion(maybeMade))) {
      e.preventDefault();
      return;
    }
    linkClick(e, 'categories');
  }

  /** Cancel: asks first when something was typed. */
  function cancel() {
    if (busy) return;
    if (dirty && !made && !confirm(leaveQuestion(maybeMade))) return;
    oncancel();
  }

  // the pane's Escape (a sheet's dialog has its own); never while a dialog is open over the page
  $effect(() => {
    if (!pane) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented || document.querySelector('dialog[open]')) return;
      e.preventDefault();
      cancel();
    };
    addEventListener('keydown', onKey);
    return () => removeEventListener('keydown', onKey);
  });

  // leaving the page (reload, close, another site) with something typed asks first
  $effect(() => {
    if (!dirty) return;
    const onLeave = (e: BeforeUnloadEvent) => e.preventDefault();
    addEventListener('beforeunload', onLeave);
    return () => removeEventListener('beforeunload', onLeave);
  });

  // a fresh list each time the form opens (a category may have been added meanwhile)
  /** The form was left. What it had started still finishes, but it moves nobody. */
  let gone = false;
  onMount(() => {
    void loadCategories();
    return () => {
      gone = true;
    };
  });

  // the cursor starts in the subject
  $effect(() => {
    subjectBox?.focus();
  });

  /** The newest rows, for a few seconds at most; the copy on this device has to do when they do not come. */
  async function freshRows() {
    try {
      await Promise.race([syncIndex(), new Promise((done) => setTimeout(done, 5000))]);
    } catch {
      // the reason for the failed Create is what matters, and it is shown without them
    }
    await tick();
  }

  /** Why Create failed, in plain words. Everything typed stays. */
  async function whyNot(e: unknown): Promise<string> {
    if (blockers.length === 0 || !(e instanceof ApiFailure) || (e.status !== 409 && e.status !== 422)) return explain(e);
    // a picked ticket may have been closed meanwhile: get the rows again to see
    await freshRows();
    if (shut.length > 0) {
      const [was, it] = shut.length === 1 ? ['was', 'it'] : ['were', 'them'];
      return `${shut.join(' and ')} ${was} closed meanwhile, so nothing is left to wait for there. Nothing was written. Take ${it} off Blocked by, then press Create again.`;
    }
    return e.code === 'conflict' ? 'Something changed while this was being saved. Nothing was written. Press Create again.' : explain(e);
  }

  /** Give up on the try that was kept and make what the form says now. The person chose it. */
  function makeNew() {
    if (!complete) return;
    attempt = null;
    lost = false;
    void save();
  }

  /** Open the ticket the first try made; what was typed since is not in it. */
  function openFirst(id: string) {
    if (dirty && !confirm(leaveQuestion(''))) return;
    dirty = false;
    oncreated(id);
  }

  /** Make the ticket. With a try kept, send that same one again instead. */
  async function save() {
    if (busy || made || (!attempt && !ready)) return;
    busy = true;
    error = '';
    firstMade = '';
    const again = attempt !== null;
    const edited = changed;
    let sent = attempt;
    try {
      if (!sent) {
        sent = await planTicket(ticket);
        const { subject: same } = sent;
        before = items.filter((i) => i.title === same).map((i) => i.id);
      }
      sending = sent.subject;
      const id = await sendTicket(sent, again);
      sending = '';
      attempt = null;
      lost = false;
      if (edited && !id) {
        error = 'The first ticket was made, but the server did not say its number. What you changed since is not in it. Find it in the list and change it there, or press Create to make this one as well.';
        return;
      }
      if (edited) {
        // it was made as it was asked for then: what is in the form now is not in it
        firstMade = id;
        void freshRows();
        return;
      }
      if (!id && picked.length > 0) {
        made = true;
        error = 'The ticket was made, but the server did not say its number, so the files were not added. Open it from the list and add them on its Files tab.';
        return;
      }
      await addAll(id, picked, 'from the New ticket form');
      holdFor(
        id,
        picked.filter((p) => p.state !== 'done'),
      );
      if (gone) {
        // left meanwhile: the list on this device still gets the new ticket
        void syncIndex();
        return;
      }
      dirty = false;
      oncreated(id);
    } catch (e) {
      if (e instanceof Unconfirmed) {
        attempt = sent;
        lost = e instanceof PlanGone;
        // it may be in the list already; also when the form was left meanwhile
        void freshRows();
        return;
      }
      attempt = null;
      lost = false;
      error = await whyNot(e);
    } finally {
      sending = '';
      busy = false;
    }
  }
</script>

<form
  class="tform"
  class:pane
  data-new-ticket
  class:dropping
  aria-labelledby={pane ? `${uid}-h` : undefined}
  {@attach dropZone(addFiles, (on) => (dropping = on))}
  onsubmit={(e) => {
    e.preventDefault();
    if (ready) void save();
  }}
>
  {#if pane}
    <div class="fhead">
      <h2 id={`${uid}-h`}>New ticket</h2>
      <button class="btn btn-quiet" type="button" data-new-ticket-cancel onclick={cancel}>Cancel</button>
    </div>
  {/if}

  <div class="fields">
    <label class="field">
      <span class="lbl">Subject <span class="req" aria-hidden="true">*</span></span>
      <input
        bind:this={subjectBox}
        type="text"
        bind:value={subject}
        required
        maxlength={MAX_SUBJECT}
        autocomplete="off"
        autocapitalize="sentences"
        aria-describedby={`${uid}-count`}
      />
      <span class="count" class:near={subject.length >= MAX_SUBJECT - 10} id={`${uid}-count`} data-testid="subject-count"
        >{subject.length}/{MAX_SUBJECT}</span
      >
    </label>

    <fieldset class="field kinds">
      <legend class="lbl">Kind</legend>
      <div class="kchips">
        {#each TICKET_KINDS as k (k)}
          <label class="kchip" class:on={kind === k}>
            <input type="radio" name={`${uid}-kind`} value={k} checked={kind === k} onchange={() => pickKind(k)} />
            <KindIcon kind={k} decorative />
            <span>{kindWord(k)}</span>
          </label>
        {/each}
      </div>
    </fieldset>

    <div class="two">
      <label class="field">
        <span class="lbl">Status</span>
        <select bind:value={status}>
          {#each statuses as s, n (s)}
            <option value={s}>{word(s)}{n === 0 ? ' (default)' : ''}</option>
          {/each}
        </select>
      </label>
      <label class="field">
        <span class="lbl">Priority</span>
        <select bind:value={priority}>
          <option value="">Not set</option>
          {#each PRIORITIES as p (p)}
            <option value={p}>{word(p)}</option>
          {/each}
        </select>
      </label>
    </div>

    <div class="two">
      <label class="field">
        <span class="lbl">Category</span>
        <select bind:value={category}>
          <option value="">Not set</option>
          {#each areas as g (g.top)}
            {#if g.codes.length > 1}
              <optgroup label={g.label}>
                {#each g.codes as c (c)}
                  <option value={c}>{labels.get(c) ?? c}</option>
                {/each}
              </optgroup>
            {:else}
              <option value={g.codes[0]}>{labels.get(g.codes[0]!) ?? g.codes[0]}</option>
            {/if}
          {/each}
        </select>
      </label>
      <label class="field">
        <span class="lbl">Due date</span>
        <input type="date" bind:value={due} />
      </label>
    </div>
    <!-- needs the server's list: without it a taken name could not be told -->
    {#if categories.list}
      {#if adding}
        <AddCategory onadded={(code) => void added(code)} oncancel={() => (adding = false)} />
      {:else}
        <div class="addrow">
          <button class="btn" type="button" data-new-category onclick={() => (adding = true)}>New category</button>
          <a class="btn btn-quiet" href={hrefFor('categories')} onclick={toCategories}>All categories</a>
        </div>
      {/if}
    {/if}

    <div class="field">
      <label class="lbl" for={`${uid}-epic`}>Parent epic</label>
      <input
        class="find"
        type="search"
        bind:value={epicWords}
        placeholder="Find an epic"
        aria-label="Find an epic"
        autocomplete="off"
      />
      <select id={`${uid}-epic`} bind:value={parent}>
        <option value="">No epic</option>
        {#each epicChoices as e (e.id)}
          <option value={e.id}>{e.id} · {e.title || '(untitled)'}</option>
        {/each}
      </select>
      {#if epics.length === 0}<span class="hint">No open epics on this device.</span>{/if}
    </div>

    <div class="field" role="group" aria-labelledby={`${uid}-blocked`} data-new-ticket-blocked>
      <span class="lbl" id={`${uid}-blocked`}>Blocked by</span>
      {#if blockers.length > 0}
        <ul class="files">
          {#each blockers as b (b.id)}
            <li data-blocker={b.id}>
              <KindIcon kind={b.kind} size={14} />
              <span class="mono">{b.id}</span>
              <span class="fname bname">{b.title || '(untitled)'}</span>
              <button class="btn btn-quiet" type="button" aria-label="Remove {b.id}" disabled={busy || made} onclick={() => (blockers = blockers.filter((x) => x.id !== b.id))}>Remove</button>
              {#if shut.includes(b.id)}<span class="bad" role="alert">{b.id} is closed, so it blocks nothing. Remove it.</span>{/if}
            </li>
          {/each}
        </ul>
      {/if}
      <ItemSearch
        items={openTickets.filter((i) => !blockers.some((b) => b.id === i.id))}
        label="Find a ticket that blocks this one"
        hideLabel
        disabled={busy || made}
        none="No open ticket on this device matches."
        onpick={(i) => (blockers = [...blockers, i])}
      />
      <span class="hint">Tickets that must be finished first. This one shows Blocked until they are closed.</span>
    </div>

    <label class="field">
      <span class="lbl">Tags</span>
      <input type="text" bind:value={tagText} placeholder="garden, spring" autocomplete="off" autocapitalize="none" aria-describedby={`${uid}-tags`} />
      <span class="hint" id={`${uid}-tags`}
        >{#if tags.length > 0}{tags.join(' · ')}{:else}Words, commas between them.{/if}{#if !tagsOk}
          (at most {MAX_TAGS}){/if}</span
      >
    </label>

    <label class="field">
      <span class="lbl">Waiting on{#if waiting}&nbsp;<span class="req" aria-hidden="true">*</span>{/if}</span>
      <input
        type="text"
        bind:value={waitingOn}
        maxlength={MAX_WAITING}
        required={waiting}
        placeholder="owner, a part, the weather"
        autocomplete="off"
      />
      {#if waiting}<span class="hint">A waiting status needs what it waits on (owner means you).</span>{/if}
    </label>

    <label class="field">
      <span class="lbl">Description</span>
      <textarea bind:value={body} rows={pane ? 8 : 5} placeholder="Why it exists, what done looks like. Markdown works."></textarea>
    </label>

    <div class="field" role="group" aria-labelledby={`${uid}-files`}>
      <span class="lbl" id={`${uid}-files`}>Files</span>
      <div class="addrow">
        <button class="btn" type="button" data-new-ticket-add-file disabled={busy || made} onclick={() => fileBox?.click()}>Add file</button>
        <span class="hint">Or drop files here. At most {MAX_FILE_MB} MB each. They are added when you press Create.</span>
        <input
          bind:this={fileBox}
          type="file"
          multiple
          hidden
          onchange={(e) => {
            addFiles([...(e.currentTarget.files ?? [])]);
            // the same file can be picked again
            e.currentTarget.value = '';
          }}
        />
      </div>
      {#if picked.length > 0}
        <ul class="files" data-new-ticket-files>
          {#each picked as p (p.key)}
            <li>
              <span class="fname">{p.file.name}</span>
              <span class="hint">{sizeText(p.file.size)}</span>
              {#if busy}
                <span class="hint" role="status">{p.state === 'sending' ? `Sending ${p.percent}%` : p.state === 'done' ? 'Added' : p.state === 'failed' ? 'Not added' : 'Waiting'}</span>
              {:else}
                <button class="btn btn-quiet" type="button" aria-label="Remove {p.file.name}" onclick={() => (picked = picked.filter((q) => q.key !== p.key))}>Remove</button>
              {/if}
              {#if p.error}<span class="bad" role="alert">Cannot be added. {p.error}</span>{/if}
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  </div>

  {#if error}<p class="bad" role="alert" data-new-ticket-error>{error}</p>{/if}
  {#if attempt && !busy}
    <div class="unsure" role="alert" data-new-ticket-unknown>
      {#if lost}
        <p>It is not known whether “{attempt.subject}” was made, and the server cannot tell any more. {maybe.length > 0 ? 'A ticket with that subject is in the list now:' : 'Look for it in the list of tickets before you make it again.'}</p>
      {:else if choosing}
        <p>“{attempt.subject}” may have been made already, as it was when you pressed Create. Find out first, or make what the form says now as a ticket of its own.</p>
      {:else}
        <p>No clear answer came back, so it is not known whether the ticket was made. Press Create again: it asks for the same ticket and never makes a second one.</p>
      {/if}
      {#if choosing}
        <div class="addrow">
          {#each maybe as m (m.id)}<button class="btn" type="button" onclick={() => openFirst(m.id)}>Open {m.id}</button>{/each}
          {#if !lost}<button class="btn" type="button" onclick={() => void save()}>Find out about the first one</button>{/if}
          <button class="btn" type="button" disabled={!complete} onclick={makeNew}>Make a new ticket</button>
        </div>
      {/if}
    </div>
  {/if}
  {#if firstMade}
    <div class="unsure" role="alert" data-new-ticket-first>
      <p>The first ticket was made: {firstMade}. What you changed since, and any files, are not in it. Open it and change it there, or press Create to make this one as well.</p>
      <div class="addrow"><button class="btn" type="button" onclick={() => openFirst(firstMade)}>Open {firstMade}</button></div>
    </div>
  {/if}
  <div class="acts">
    {#if missing.length > 0}<p class="hint why" data-new-ticket-missing>Needs {missing.join(' and ')}.</p>{/if}
    {#if pane}<button class="btn" type="button" onclick={cancel}>Cancel</button>{/if}
    <button class="btn btn-primary" type="submit" disabled={!ready}>{busy ? 'Creating' : 'Create'}</button>
  </div>
</form>

<style>
  .tform {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    min-width: 0;
  }

  /* the pane: the fields scroll, the heading and the buttons stay */
  .tform.pane {
    flex: 1;
    min-height: 0;
    gap: 0;
  }

  .fhead {
    display: flex;
    align-items: center;
    gap: var(--sp-3);
    padding-bottom: var(--sp-3);
    border-bottom: 1px solid var(--line);
  }

  .fhead h2 {
    flex: 1;
    margin: 0;
    font-size: var(--fs-l);
  }

  .fields {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    min-width: 0;
  }

  .pane .fields {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: var(--sp-4) 2px;
  }

  .two {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-3);
  }

  .two > .field {
    flex: 1 1 12rem;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }

  .tform.dropping {
    outline: 2px dashed var(--live);
    outline-offset: 2px;
  }

  .addrow,
  .files li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2);
  }

  .addrow .hint {
    flex: 1 1 12rem;
  }

  .files {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: var(--sp-1);
  }

  .unsure {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-3);
    border: 1px solid var(--needs);
    border-radius: var(--radius-s);
    font-size: var(--fs-s);
  }

  .unsure p {
    margin: 0;
  }

  .mono {
    font-family: var(--font-mono);
    font-size: var(--fs-s);
  }

  .bname {
    flex: 1;
  }

  .fname {
    min-width: 0;
    overflow-wrap: anywhere;
  }

  .files .bad {
    flex-basis: 100%;
    font-size: var(--fs-s);
  }

  .lbl {
    font-size: var(--fs-s);
    color: var(--text-dim);
    padding: 0;
  }

  .req {
    color: var(--needs);
  }

  select,
  input,
  textarea {
    min-height: 40px;
    font: inherit;
    font-size: var(--fs-m);
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-3);
    color: var(--text);
    min-width: 0;
  }

  textarea {
    padding: var(--sp-2) var(--sp-3);
    resize: vertical;
    line-height: var(--lh);
  }

  .find {
    margin-bottom: var(--sp-1);
  }

  .kchips {
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-2);
  }

  .kchip {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 34px;
    padding: 0 var(--sp-3);
    border: 1px solid var(--line-strong);
    border-radius: 999px;
    color: var(--text-dim);
    font-size: var(--fs-s);
    cursor: pointer;
  }

  .kchip.on {
    border-color: var(--live);
    color: var(--text);
    background: var(--live-soft);
  }

  /* the radio itself is drawn by its chip; it stays focusable */
  .kchip input {
    position: absolute;
    inset: 0;
    opacity: 0;
    margin: 0;
    min-height: 0;
    cursor: pointer;
  }

  .kchip:has(input:focus-visible) {
    outline: 2px solid var(--live);
    outline-offset: 2px;
  }

  .count {
    align-self: flex-end;
    color: var(--text-dim);
    font-size: var(--fs-xs);
  }

  .count.near {
    color: var(--needs);
  }

  .hint {
    color: var(--text-dim);
    font-size: var(--fs-xs);
  }

  .acts {
    display: flex;
    align-items: center;
    justify-content: flex-end;
    gap: var(--sp-2);
  }

  .pane .acts {
    padding: var(--sp-3) 0;
    border-top: 1px solid var(--line);
  }

  .why {
    flex: 1;
    margin: 0;
  }

  .bad {
    margin: 0;
    color: var(--down);
  }

  .pane .bad {
    padding-top: var(--sp-2);
  }

  /* a touch screen or the phone's sheet: every control is a 44 px target, 16 px text (no zoom on focus) */
  .tform:not(.pane) :is(select, input:not([type='radio']), textarea, .kchip, .btn) {
    min-height: 44px;
    font-size: 16px;
  }

  @media (pointer: coarse) {
    .tform :is(select, input:not([type='radio']), textarea, .kchip, .btn) {
      min-height: 44px;
      font-size: 16px;
    }
  }
</style>
