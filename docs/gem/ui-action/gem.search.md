---
id: gem.search
kind: ui-action
summary: Search every page (offline) (action gem.search)
group: filter
spec_hash: 67ba29f7c4089212
---

# gem.search

`/` opens the search line. Type words: a page must contain every word, and its id counts for more than its summary, which counts for more than its text. The list narrows as you type; `enter` keeps the search, `esc` puts the old one back. The words are marked on the page.

```
/ devices          the pages about devices
/ get registry     pages that mention both
```

It searches the pages already loaded, so it works with ARCADE out of reach. A page nobody has written yet is found by its name only.

Why: the answer to "what was that key called" should be four keystrokes away.
