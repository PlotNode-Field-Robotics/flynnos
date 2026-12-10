---
id: more
kind: web-screen
summary: More: Work, this build, install, the way to Review, Views, Security, Decisions, Loops and GitHub, and Appearance (theme, text size, motion)
spec_hash: 0985d1ff883723d5
---

# more

The rest, at `/more`: **Work** (see `web-screen/work`), **Review** (see `web-screen/review`), **Views** (see `web-screen/views`), **Security** (see `web-screen/security`), **Decisions** (the read-only decision register, see `web-screen/decisions`), **Checkpoints and open loops** (see `web-screen/loops`), **GitHub** (see `web-screen/github`), **This build** (the app's version, the server's, and whether an update is ready) and **Install on a device** (how to add FlynnOS to an iPhone Home Screen: Safari, Share, Add to Home Screen; or the install icon in Chrome).

**Appearance** is a section on the same screen. Three choices, each a row of big buttons (at least 44 px) that you tap to change at once:

- **Theme**: Field Kit (the default: deep ink, cool greys, cyan for live), Amber BBS (warm amber on near black, one monospace face, square corners), and Neon Tiling (blue-black panes with thin bright outlines and magenta for live). The meaning colours keep their meaning in every theme: live, needs you, up, down.
- **Text size**: Small, Default, Large, Larger, Largest. It scales the type, the spacing and the layout together, so nothing breaks at the largest.
- **Motion**: Full or Reduced. Reduced stops the decorative animation (the sign-in floor, slide-ins).

The choices are kept on this device only, in the browser's own storage, and are never sent to the server; each device keeps its own. They are applied before the first paint, so the page does not flash the wrong look. A first visit always starts on Field Kit; the motion setting starts from the device's reduced-motion preference once and is saved, and after that your choice wins. Every theme's text and control colours are checked against WCAG contrast (4.5:1 for text, 3:1 for large text and controls) in CI, so a new look cannot ship unreadable.

Why: the few things that are not a place of their own, kept one tap from anywhere in the bottom bar.
