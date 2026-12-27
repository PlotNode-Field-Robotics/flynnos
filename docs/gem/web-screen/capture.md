---
id: capture
kind: web-screen
summary: Write a thought down in one box and press once; if there is no connection it waits on this device and is sent later, in order
spec_hash: 13881b28a3e509ad
---

# capture

Address: `/capture`

Capture is for a thought you do not want to lose. You type it, press once, and it lands in the inbox as an idea ticket, with no kind to choose, or you pick Note to save it as a note of your own. If the server cannot be reached, it is kept on this device and sent when the connection is back. The page holds what is still waiting and what the server refused.

## What you can do

- **Capture from anywhere.** The plus at the top right of every signed-in screen, or the shortcut `g c`, opens a Capture box in the middle of the screen. It has two choices. Ticket (idea) is picked when the box opens and saves the text as an idea. Note saves it as a quick note of your own, shown on Notes; a note may run to 2000 characters, an idea to 80. Both wait on this device when there is no connection and go later, like any capture; a waiting note is marked "note" on the Capture page. Save, or Enter, files it. Shift and Enter makes a new line.
- **Capture on the page.** Here there is one box, "Capture a thought", the same two choices as the plus, Ticket (idea) and Note, and the button Capture it. Enter files it too; Shift and Enter makes a new line; a note keeps it, an idea is filed as one line. An idea is at most 80 characters and a note 2000, and a counter shows when you get near it.
- **Read the answer.** "Captured as FT-n, an idea ticket in the inbox." or "Saved as NT-n, a note on Notes." says where it landed. "Already captured." or "Already saved." means the same thought had been filed before, and nothing was doubled. "Saved on this device. It is waiting to send, and goes when the server is back." means it is queued.
- **Check what is waiting.** Waiting to send (N) lists the thoughts kept on this device and why they wait. They go oldest first, one at a time, when the browser comes back online, about every 20 seconds while it keeps failing, and when you sign in. Send now tries at once.
- **Fix what was refused.** Refused (N) lists a thought the server turned down, with the reason. Edit puts it back in the box. Discard throws it away. A refused thought does not hold back the ones after it.

## Example

The app is open and you lose signal on a site. You open the Capture box, type "Check the pump seal", and press Save. It says it is waiting to send. An hour later you are back online. The thought is sent by itself and now exists as an idea in the inbox. Press Send now if you do not want to wait.

## When something goes wrong

- **Offline or the server is down:** the thought waits in the list and is sent later. It survives a reload and closing the browser. If this device cannot keep it, the page says "Do not close this page until they are sent."
- **Started or reloaded with no signal:** the app shows the sign-in page ("Cannot reach the server"), and Capture cannot be opened until the server answers and you press Try again. An app that was already open stays as it is.
- **Signed out:** "You are signed out. These go when you sign in again." Signing out on purpose asks first, and says how many unsent captures will be lost.
- **Empty or too long:** "Type something to capture first." or "Too long: 80 characters at most." (2000 for a note).

## See also

- [Search](../web-screen/search.md): another way to capture, when nothing matches
- [Notes](../web-screen/notes.md): where a captured note shows
- [Security](../web-screen/security.md): the sign out warning
- [idea](../item-kind/idea.md): what a capture becomes
- [capture](../plan-op/capture.md): the change behind it
