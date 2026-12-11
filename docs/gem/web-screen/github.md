---
id: github
kind: web-screen
summary: GitHub status from PERISCOPE: open pull requests, runs and red main branches, read only
spec_hash: 63f2390f01e4ecc0
---

# github

What GitHub looked like the last time PERISCOPE looked, at `/github` (All screens, then GitHub). Read only: nothing here writes to GitHub, and the Portal never holds a GitHub token. The server reads the same saved PERISCOPE state the `brief` tool reads, so this screen and Claude see one picture.

- **Red first:** repositories whose main branch is failing come first, with the failing workflow names in words (not only a colour). Then the rest by name.
- **Per repository:** whether main is red, green or not observed yet; how many runs are running and queued; what is building now; and the open pull requests, newest first, each with its number, title, a Draft tag, how long ago it was updated and a link to it on GitHub. PERISCOPE does not watch checks per pull request, and the screen says so rather than showing a made-up tick.
- **Outside text:** pull request titles are written by other people. They are shown as plain text under a visible "Outside text" label, never as markup or links.
- **How old it is:** the screen says when PERISCOPE last looked. If that is more than ten minutes ago, or PERISCOPE has never reported, or the server cannot be reached, it says **Old.** or "has not reported yet" and shows the real age. It never hides the age and never fills a gap (RL-16).
- **Problems:** when PERISCOPE could not read a repository, the reason is shown as the server passes it, with web addresses and anything that looks like a key removed.
- **Links** go to github.com and are made from the repository name and the number only, with `rel="noopener noreferrer"`. A name that is not a plain owner/name gets no link.

Example: after a merge, main goes red. Open All screens, GitHub: that repository is at the top, "Main is red", "Failing on main: ci", and "Observed by PERISCOPE 2 min ago".

Why: "where are we?" should be answered without opening GitHub or asking Claude, and a status screen that looks calm because its data is old is worse than none. Every control is at least 44px and has a visible label (touch first).
