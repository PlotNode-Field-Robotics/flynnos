---
id: guides
kind: web-screen
summary: Step-by-step setups for a bench instrument, with the key or jack to use lit on a picture of its panel
spec_hash: 4d64416dae717725
---

# guides

Address: `/guides`

One guide opens at `/guides?g=owon-xdm1241`, and one test of it at `/guides?g=owon-xdm1241&t=resistance`. Guides walks you through setting up a bench instrument for one test, one step at a time, on a picture of the instrument itself. There are four guides: the OWON XDM1241 meter, the PD trigger board, the KM003C USB-C power meter, and the SAW 9 bench setup that chains them. Open one from Guides in the side menu, or from the instrument's Codex page.

## What you can do

- **Pick an instrument.** `/guides` lists every guide with a picture of the instrument and its tests.
- **Pick a test.** The row of buttons along the top holds the guide's tests. For the meter: resistance, DC and AC voltage, DC and AC current, continuity, diode, capacitance, frequency and temperature. For the trigger board: Set 9 V and Find the + screw. For the KM003C: Hook up and No reading. The SAW 9 bench setup has one, Bench setup. Picking one starts it at step 1.
- **Follow the steps.** Each step says one thing to do in large type, and why under it. A pink outline pulses on the exact key, jack or port. The picture switches to the back panel when a step is about a socket there. Next and Back move one step; on a computer the arrow keys do too. On the last step Next says Start over.
- **The safety line.** Step 1 of every test starts with its safety line, in a red-edged box. It stays under the page for the rest of the test.
- **Wake the meter.** In the meter guide, after the power step comes the auto power-off step: the meter turns itself off when it is left alone, so wake it with the power button before you carry on.
- **Check polarity first.** The SAW 9 bench setup has the meter read the barrel plug before it goes into the breadboard module. A minus reading says the wires are swapped and to stop.
- **Type what you read.** Some steps ask what the screen says, for example the 1 kΩ resistor or the 9 V at the barrel plug. Type the number and the page says pass, or that it is outside the range and what to check.
- **Copy the result.** The last step of the meter's resistance test, and of the SAW 9 bench setup, shows one line with the readings you typed, and Copy this line puts it on the clipboard to paste to Claude.
- **Close-up or whole panel.** Close-up zooms on the lit spot; Whole panel shows the full picture. A phone starts in Close-up, a computer in Whole panel.
- **Explore.** Explore outlines every key, jack and port. Tap one to see its name, what it does and where the manual says so. On the meter, Front and Back switch sides.
- **It remembers.** This device keeps the test and step you were on, your choices and what you typed, so a reload carries on where you were.

## Where the words come from

Every key name, jack name and step comes from the instrument's own manual or card and its Codex page, and each explained part says where. The meter's screen pictures are sketches, not screenshots; each one says "sketch" in its corner. The trigger board picture is a photo of Flynn's own board and its card; the KM003C and the SAW 9 chain are drawings made for the guide. Nothing on this page comes from the server and nothing you type leaves this device.

## Not built yet

A live reading from SAW beside the step is a later step. The page has its place ready but shows nothing there today.

## Example

You open Guides, pick the OWON meter and Resistance. Step 1 lights the two power sockets on the back and says to leave them empty. You press Next through plugging in the leads, power, waking it and resistance mode, then type 1.0002 for the 1 kΩ resistor and see Pass.

## When something goes wrong

- **Offline or the server is down:** the guide still works once this device has opened the Portal before, because the steps and pictures come with the app, not from the server.
- **A guide name that does not exist:** the page says so and lists the guides.
- **Storage is off:** the page works, but forgets your place when you leave.

## See also

- [Item](../web-screen/item.md): the meter's Codex page
- [Devices](../web-screen/devices.md): SAW and the other machines
