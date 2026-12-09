---
id: flynnos-exam run
kind: cli
summary: flynnos-exam run --config FILE [--dry-run]
spec_hash: 17200ce4980ff3cd
---

# flynnos-exam run

`flynnos-exam run` checks that a brand-new Claude session can find its feet from FlynnOS alone. It starts a fresh headless session that has only the wake text and FlynnOS's read tools (`brief`, `find`, `get`), and asks five questions whose answers are exact ids or words:

1. who are you here (the agent name);
2. the first item in the suggested next work;
3. the first item waiting on Flynn;
4. Flynn's newest decision (`F-n`);
5. is it safe to act (yes, partial or no).

The answers are read from FlynnOS just before and just after the run, so work that lands meanwhile costs no point. The score (0 to 5) is printed as one JSON line and, with `record` in the config, saved as a meter reading.

```sh
flynnos-exam run --config ~/.config/flynnos/exam.json --dry-run   # questions and answers, no model
flynnos-exam run --config ~/.config/flynnos/exam.json
```

The config names the examiner's door, the examinee's agent name and MCP config (its own key), the wake text file, and optionally the model and the asset and meter to record on. It runs on the Mac, never on GitHub: it needs the live chain.

Why: the orientation build's acceptance test as a number, weekly and after any wake change, so Flynn is not the one who notices drift (orientation Stage 7). A steady 5/5 also opens the Portal's "talk about this" links (F-057.4).
