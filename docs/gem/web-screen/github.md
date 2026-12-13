---
id: github
kind: web-screen
summary: What GitHub looked like the last time PERISCOPE checked: open pull requests, running jobs and which repositories have a red main branch
spec_hash: 63f2390f01e4ecc0
---

# github

Address: `/github`

GitHub answers "where are we?" without opening GitHub or asking Claude. It shows what PERISCOPE saw on its last look, which is the same picture Claude gets. It is read only: nothing here writes to GitHub, and the Portal never holds a GitHub token. Open it from the More group in the side menu.

## What you can do

- **Spot red first.** A repository whose main branch is failing comes first, with "Main is red" and "Failing on main:" followed by the names of the failing workflows. Then the rest by name. A repository shows "Main is green" or "Main not observed yet" otherwise.
- **Read a repository.** It says how many jobs are running and queued, and when it was last looked at. "Building now" lists each job with its workflow, branch and start time.
- **Read the pull requests.** Open pull requests (n) lists the newest ones with the number, the title, a Draft tag, and how long ago it was updated. "Open #12 on GitHub" opens it on github.com in a new tab. The page says that checks per pull request are not observed, instead of showing a made-up tick. If there are more than shown, it says "Showing the newest N of M."
- **Go to GitHub.** Each repository has a link to it and a link to its runs.

Pull request titles are written by other people, so the page labels them "Outside text" and shows them as plain text, never as markup or links.

## Example

After a merge, main goes red. You open GitHub and the repository is at the top: "Main is red", "Failing on main: ci", and "Observed by PERISCOPE 2 minutes ago". You open the runs link to see why.

## When something goes wrong

- **Offline or the server is down:** the page says "Cannot reach the server. This is the last answer, as of" and how long ago. Try again asks once more. With no earlier answer it says "GitHub status is not available right now."
- **Old data:** if PERISCOPE has not reported lately, the line starts with "Old." and shows the real age. If it never reported, the page says "PERISCOPE has not reported yet, so there is nothing to show. Nothing is guessed."
- **A repository could not be read:** the page shows "Problems reading GitHub" with the reason, with web addresses and anything that looks like a key removed.
- **Not set up:** "GitHub status is not set up on this server."

## See also

- [Home](../web-screen/home.md): the health of your machines
- [Work](../web-screen/work.md): the tickets behind the pull requests
