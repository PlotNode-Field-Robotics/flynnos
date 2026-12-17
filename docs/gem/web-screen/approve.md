---
id: approve
kind: web-screen
summary: Where you say yes or no to an agent's change to power equipment, with Face ID on the iPhone set up for approvals
spec_hash: 57822dc2da0650d4
---

# approve

Address: `/approve/<id>`

An agent may ask to change a setting on power equipment, such as an inverter or a charger. It never does it by itself. The request waits on this page until you approve it with Face ID on your iPhone. The agent gives you the link, and the request also shows in Notifications while it waits.

## What you can do

- **Read what will run.** What will run comes from the plan itself. Each step shows the device, the action, the setting with its old and new value, every argument, and the reason written in the plan.
- **Read the agent's words.** The agent's words sit under it: a one line summary, then Equipment, Setting, From, To, Why, What could go wrong, How to put it back and Sources. If they disagree with the plan, the plan is what runs, so deny it.
- **Approve.** Approve with Face ID asks for a fresh Face ID check. Your yes is good for exactly this plan, once, for five minutes. Nothing is sent to the device yet: that step is not built, so the page says it only recorded your yes.
- **Deny.** Deny with Face ID asks for its own Face ID check. Nothing runs and the agent is told no.
- **Watch the clock.** You have two minutes from opening it. The page counts the seconds left. When time is up both buttons switch off and nothing runs. The agent has to ask again.

Only the iPhone set up for approvals can open, approve or deny. Anywhere else the page says "Open this on your iPhone". Five failed Face ID checks turn the request down.

## Example

An agent asks to lower the charge current of Inverter A. Your phone shows it in Notifications and you open the row. Under What will run you read `charge_current_limit` going from 40 to 30, and the agent's words say the same. You press Approve with Face ID. The page says "Approved" and "Approved for exactly this plan, once".

## When something goes wrong

- **Offline or no answer:** the page says "Cannot reach the server. Nothing changed." and nothing runs. You can try again while the time lasts.
- **Face ID cancelled or timed out:** nothing changed, and you can try again until the two minutes are up.
- **Not found, already decided or out of time:** the page names the case, for example "No such request", "Already decided" or "This request ran out of time", and nothing runs.

## See also

- [Notifications](../web-screen/notifications.md): where a waiting request shows up
- [Security](../web-screen/security.md): your passkeys and devices
- [Work](../web-screen/work.md): what else waits on you
- [flynnosd owner approval-device](../cli/flynnosd_owner_approval-device.md): set up the approval iPhone, once
