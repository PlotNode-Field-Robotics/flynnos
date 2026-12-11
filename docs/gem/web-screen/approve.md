---
id: approve
kind: web-screen
summary: Approve a power change: the exact change from the plan, the agent's words beside it, approve or deny with Face ID on the iPhone set up for approvals
spec_hash: 57822dc2da0650d4
---

# approve

The physical OK page, at `/approve/<id>`. When an agent wants to change a setting on power equipment (an inverter or a charger), nothing is sent to the device. The change waits here until you approve it on your iPhone with Face ID. The agent gives you the link in the chat, and every open Portal lists it under **Notifications** (the bell at the bottom of the side menu, with a count bubble) while it waits; the row opens this page.

- **What will run** is the plan itself: each device, the action, the setting and its old and new value, every argument, and the plan's own reason. The server reads it from the stored plan that your Face ID is bound to, never from the address or the agent's text.
- **The agent's words** sit beside it: its one-line summary and its safety case (equipment, setting, from, to, why, what could go wrong, how to put it back, sources). If the words and the plan disagree, the plan is what would run: deny it.
- **Approve with Face ID** and **Deny with Face ID** each ask for a fresh Face ID check. Each signs its own challenge, made for this one request and this one opening, so a "no" can never be used as a "yes" and an old answer never works again.
- **Two minutes** from opening. The page counts down; when time is up nothing runs and the agent has to ask again. An approval is good for exactly this plan, once, within five minutes. Nothing makes the change yet: the step that would send it to the device is not built, so approving only records your yes. Five failed checks turn the request down.
- **Only the iPhone set up for approvals** can open, approve or deny. On the Mac (or any other session) the page says to open it on the iPhone. Set the iPhone up once with `sudo flynnosd owner approval-device`. Agent tokens are refused.

The page runs under its own strict page rules (no service worker, never inside a frame, never cached).

Example: an agent proposes lowering Inverter A's charge current. Your phone's Notifications list shows it; you open the row, read `charge_current_limit 40 → 30` under What will run, check the agent's case says the same, and tap Approve with Face ID.

Why: changes to power equipment can hurt equipment or people, so an agent never makes one on its own. Your Face ID on the phone, bound to the exact change you read, is the only thing that lets it run (RL-60). This is a seatbelt, not a lock: an agent with root on the server could still go around it.
