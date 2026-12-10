<script lang="ts">
  // The load screen: the FlynnOS wordmark in text, neon on dark, shown only
  // while the first data is on its way. It is a status, not a timer: the
  // caller removes it the moment data (or a failure) arrives, and nothing here
  // waits for anything. Pure text and CSS: no image, no script, no inline
  // style (CSP). Screen readers get the label; the art is hidden from them.
  import { floor, wordmark } from './loadArt';

  const rows = wordmark();
  const rails = floor(rows[0]!.length);
</script>

<div class="boot" role="status" aria-label="Loading FlynnOS" data-testid="load-screen">
  <pre class="art" aria-hidden="true"><span class="r1">{rows[0]}</span>
<span class="r2">{rows[1]}</span>
<span class="r3">{rows[2]}</span>
<span class="r4">{rows[3]}</span>
<span class="r5">{rows[4]}</span></pre>
  <pre class="floor" aria-hidden="true"><span class="f1">{rails[0]}</span>
<span class="f2">{rails[1]}</span>
<span class="f3">{rails[2]}</span></pre>
</div>

<style>
  .boot {
    min-height: 60dvh;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: var(--sp-3);
    overflow: hidden;
  }

  pre {
    margin: 0;
    font-family: var(--font-mono);
    line-height: 1.05;
    white-space: pre;
    user-select: none;
  }

  .art {
    font-size: clamp(0.5rem, 2.6vw, 1rem);
    font-weight: 700;
    animation: glow 2.4s ease-in-out infinite alternate;
  }

  .floor {
    font-size: clamp(0.5rem, 2.6vw, 1rem);
    opacity: 0.55;
  }

  /* cyan at the top, orange at the bottom, both from the theme's own colours */
  .r1,
  .r2 {
    color: var(--live);
  }
  .r3 {
    color: color-mix(in srgb, var(--live) 50%, var(--needs));
  }
  .r4,
  .r5 {
    color: var(--needs);
  }
  .f1 {
    color: var(--needs);
  }
  .f2 {
    color: var(--live);
  }
  .f3 {
    color: var(--text-faint);
  }

  .art span {
    text-shadow: 0 0 0.5em currentColor;
  }

  @keyframes glow {
    from {
      opacity: 0.8;
    }
    to {
      opacity: 1;
    }
  }

  /* decoration stops when the person asks for less motion: the saved setting
     (data-motion) and the device preference both count */
  :global(html[data-motion='reduced']) .art {
    animation: none;
  }
  @media (prefers-reduced-motion: reduce) {
    .art {
      animation: none;
    }
  }
</style>
