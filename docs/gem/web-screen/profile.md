---
id: profile
kind: web-screen
summary: Profile: Flynn's appearance (theme, text size, motion), how the side menu sits (docked, auto or hidden), and the way to Security, kept on this device
spec_hash: f7b2b9ccc36d7349
---

# profile

Flynn's profile, at `/profile` (tap the name at the bottom of the side menu). Appearance lives here and only here; every other setting is on Settings.

- **Theme:** Field Kit (the default: deep ink, cool greys, cyan for live), Amber BBS (warm amber on near black, one monospace face, square corners), and Neon Tiling (blue-black panes with thin bright outlines and magenta for live). The meaning colours keep their meaning in every theme: live, needs you, up, down.
- **Text size:** Small, Default, Large, Larger, Largest. It scales the type, the spacing and the layout together, so nothing breaks at the largest.
- **Motion:** Full or Reduced. Reduced stops the decorative animation (the sign-in floor, slide-ins).
- **Side menu:** Docked keeps it at the left on a big screen, and the menu button makes it narrow. Auto opens it wide on a wide screen and makes it a narrow rail on a smaller one. Hidden keeps it behind the menu button on every screen size. On a phone it is always behind the menu button.
- **Security:** a link to the Security page (passkeys, devices, tokens, sign out).

Each choice is a row of big buttons (at least 44 px) that you tap to change at once. Everything here is kept on this device only, in the browser's own storage, and is never sent to the server; each device keeps its own. The look is applied before the first paint, so the page does not flash the wrong look. A first visit always starts on Field Kit; the motion setting starts from the device's reduced-motion preference once and is saved, and after that your choice wins. Every theme's text and control colours are checked against WCAG contrast (4.5:1 for text, 3:1 for large text and controls) in CI, so a new look cannot ship unreadable.

Why: these are the settings Home Assistant keeps on the profile (FT-541).
