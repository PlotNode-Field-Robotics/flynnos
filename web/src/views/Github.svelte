<script lang="ts">
  // GitHub status: what PERISCOPE last saw, read only. Open pull requests per
  // repository, runs in progress, and red main branches first. Everything
  // here is outside data (titles are written by other people): it is shown as
  // plain text with a visible label, never as markup. Links go to github.com
  // and are built from the repository name and the number only. If PERISCOPE
  // has not reported lately the screen says so and shows how old the data is;
  // it never hides the age or fills a gap (RL-16).
  import { onMount } from 'svelte';
  import { github, githubUrl, refreshGithub, startGithub } from '../lib/github.svelte';
  import { ago } from '../lib/homeTiles.svelte';
  import type { GithubRepo } from '../lib/types';

  onMount(() => startGithub());

  // when the last ask failed, what is on screen is older by however long ago it worked
  const offlineAge = $derived(github.failed && github.okAt !== null ? (github.now - github.okAt) / 1000 : 0);
  const age = $derived(github.data?.age_s == null ? null : github.data.age_s + offlineAge);
  const stale = $derived(
    github.data !== null &&
      (github.data.stale ||
        github.failed ||
        (age !== null && github.data.stale_after_s !== undefined && age > github.data.stale_after_s)),
  );

  const mainWord = (r: GithubRepo) =>
    r.main_state === 'red' ? 'Main is red' : r.main_state === 'green' ? 'Main is green' : 'Main not observed yet';
</script>

<div class="page">
  <h1>GitHub</h1>
  <p class="outside" data-outside-label>
    <strong>Outside text.</strong> Pull request titles and names come from GitHub and are shown as written.
  </p>

  {#if github.loading}
    <p class="quiet" role="status">Checking GitHub status</p>
  {:else if github.failed && !github.data}
    <div class="quiet">
      <p role="status">GitHub status is not available right now.</p>
      <button type="button" class="again" onclick={() => void refreshGithub()}>Try again</button>
    </div>
  {:else if github.data && !github.data.configured}
    <p class="quiet">GitHub status is not set up on this server.</p>
  {:else if github.data}
    {#if github.failed}
      <div class="notice" role="status" data-stale="true">
        <p>Cannot reach the server. This is the last answer, as of {ago(offlineAge)}.</p>
        <button type="button" class="again" onclick={() => void refreshGithub()}>Try again</button>
      </div>
    {/if}
    {#if !github.data.reported}
      <p class="notice" role="status" data-stale="true">
        PERISCOPE has not reported yet, so there is nothing to show. Nothing is guessed.
      </p>
    {:else}
      <p class="observed" data-stale={stale} role="status">
        {#if stale}<strong>Old.</strong>{/if}
        Observed by PERISCOPE {age === null ? 'at an unknown time' : ago(age)}.
        {#if stale && !github.failed}PERISCOPE has not reported lately; what follows may be out of date.{/if}
      </p>
    {/if}

    {#if github.data.errors.length > 0}
      <section aria-label="Problems reading GitHub" class="problems">
        <h2>Problems reading GitHub</h2>
        <ul>
          {#each github.data.errors as e, i (i)}
            <li><strong>{e.repo}</strong>: {e.error}</li>
          {/each}
        </ul>
      </section>
    {/if}

    {#each github.data.repos as r (r.repo)}
      {@const repoUrl = githubUrl(r.repo, 'repo')}
      {@const actionsUrl = githubUrl(r.repo, 'actions')}
      <section class="repo" data-repo={r.repo} data-main={r.main_state} aria-label={r.name}>
        <header>
          <h2>{r.name}</h2>
          <span class="main" data-state={r.main_state}>{mainWord(r)}</span>
        </header>
        {#if r.main_state === 'red'}
          <p class="red">Failing on {r.main}: {r.main_red.join(', ')}</p>
        {/if}
        <p class="meta">
          {r.runs.running} running, {r.runs.queued} queued.
          {#if r.polled_age_s !== null}Looked at {ago(r.polled_age_s + offlineAge)}.{:else}Not looked at yet.{/if}
          Checks per pull request are not observed.
        </p>
        {#if r.error}<p class="problem">Last look failed: {r.error}</p>{/if}

        {#if r.jobs.length > 0}
          <h3>Building now</h3>
          <ul class="rows" data-jobs>
            {#each r.jobs as j, i (i)}
              <li>
                <span class="grow">{j.workflow}: {j.job} <span class="dim">on {j.branch}</span></span>
                {#if j.started_age_s !== null}<span class="dim">started {ago(j.started_age_s + offlineAge)}</span>{/if}
              </li>
            {/each}
          </ul>
        {/if}

        <h3>Open pull requests ({r.open_prs_total})</h3>
        {#if r.open_prs.length === 0}
          <p class="dim">None open.</p>
        {:else}
          <ul class="rows" data-prs>
            {#each r.open_prs as p (p.pr)}
              {@const url = githubUrl(r.repo, 'pull', p.pr)}
              <li data-pr={p.pr}>
                <span class="grow">
                  <span class="num">#{p.pr}</span>
                  <span class="title" data-outside>{p.title}</span>
                  {#if p.draft}<span class="tag">Draft</span>{/if}
                </span>
                <span class="dim">
                  {p.updated_age_s === null ? 'age unknown' : `updated ${ago(p.updated_age_s + offlineAge)}`}
                </span>
                {#if url}
                  <a class="out" href={url} target="_blank" rel="noopener noreferrer"
                    >Open #{p.pr} on GitHub<span class="sr"> (opens github.com)</span></a
                  >
                {/if}
              </li>
            {/each}
          </ul>
          {#if r.open_prs_total > r.open_prs.length}
            <p class="dim">Showing the newest {r.open_prs.length} of {r.open_prs_total}.</p>
          {/if}
        {/if}

        <p class="links">
          {#if repoUrl}<a class="out" href={repoUrl} target="_blank" rel="noopener noreferrer"
              >{r.name} on GitHub<span class="sr"> (opens github.com)</span></a
            >{/if}
          {#if actionsUrl}<a class="out" href={actionsUrl} target="_blank" rel="noopener noreferrer"
              >{r.name} runs<span class="sr"> (opens github.com)</span></a
            >{/if}
        </p>
      </section>
    {/each}
    {#if github.data.reported && github.data.repos.length === 0}
      <p class="quiet">PERISCOPE is not watching any repository.</p>
    {/if}
  {/if}
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--sp-3);
    max-width: 80ch;
  }

  h2,
  h3 {
    margin: 0;
  }

  h2 {
    font-size: var(--fs-l);
  }

  h3 {
    font-size: var(--fs-m);
    color: var(--text-dim);
    font-weight: 500;
  }

  .outside,
  .observed,
  .quiet,
  .meta,
  .dim {
    margin: 0;
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .quiet {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-3);
  }

  .quiet p,
  .notice p {
    margin: 0;
  }

  .observed[data-stale='true'],
  .notice {
    margin: 0;
    padding: var(--sp-3) var(--sp-4);
    border-radius: var(--radius);
    border: 1px solid var(--line-strong);
    background: var(--ink-3);
    color: var(--text);
    font-size: var(--fs-s);
  }

  .notice {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-3);
  }

  .problems,
  .repo {
    display: flex;
    flex-direction: column;
    gap: var(--sp-2);
    padding: var(--sp-4);
    border-radius: var(--radius);
    background: var(--ink-2);
    border: 1px solid var(--line);
    border-left-width: 3px;
  }

  .repo[data-main='green'] {
    border-left-color: var(--up);
  }

  /* red also says "red" in words; the colour is never the only signal */
  .repo[data-main='red'] {
    border-left-color: var(--down, var(--line-strong));
  }

  .repo[data-main='unknown'] {
    border-left-color: var(--line-strong);
  }

  header {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--sp-2);
  }

  .main {
    font-size: var(--fs-s);
    font-weight: 600;
  }

  .red,
  .problem {
    margin: 0;
    font-size: var(--fs-s);
    font-weight: 600;
  }

  .problems ul {
    margin: 0;
    padding-left: var(--sp-4);
    font-size: var(--fs-s);
  }

  .rows {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }

  .rows li {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--sp-2) var(--sp-3);
    padding: var(--sp-2) 0;
    min-height: 44px;
    border-top: 1px solid var(--line);
  }

  .grow {
    flex: 1 1 18ch;
    overflow-wrap: anywhere;
  }

  .num {
    font-weight: 600;
  }

  .tag {
    margin-left: var(--sp-2);
    padding: 0 var(--sp-2);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-s);
    font-size: var(--fs-s);
    color: var(--text-dim);
  }

  .links {
    margin: 0;
    display: flex;
    flex-wrap: wrap;
    gap: var(--sp-3);
  }

  .out,
  .again {
    display: inline-flex;
    align-items: center;
    min-height: 44px;
    min-width: 44px;
    padding: 0 var(--sp-3);
    border-radius: var(--radius-s);
    border: 1px solid var(--line-strong);
    background: var(--ink-3);
    color: var(--text);
    font: inherit;
    font-size: var(--fs-s);
    text-decoration: none;
    cursor: pointer;
  }

  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
