---
id: profile
kind: web-screen
summary: How the Portal looks and where its side menu sits, saved on this device
spec_hash: f7b2b9ccc36d7349
---

# profile

Address: `/profile`

Profile is where you set the look of the Portal on the device in your hand: the theme, the text size, the motion and the side menu. It shows your name, Flynn, at the top. Open it by tapping the name at the bottom of the side menu. Everything here is kept on this device only, and each device keeps its own.

## What you can do

- **Pick a Theme.** Field Kit (deep ink, cool greys, cyan for live) is the default. Amber BBS is warm amber on near black with one monospace face and square corners. Neon Tiling is blue-black panes with thin bright outlines and magenta for live. The colours that mean live, needs you, up and down keep their meaning in every theme.
- **Pick a Text size.** Small, Default, Large, Larger or Largest. It scales the type, the spacing and the layout together. A sample line shows the result.
- **Pick Motion.** Full or Reduced. Reduced stops the decorative animation. The first time, it follows your device's own reduced motion setting. After you choose, your choice wins.
- **Pick the Side menu.** Docked keeps it at the left on a big screen, and the menu button makes it narrow. Auto opens it wide on a wide screen and as a narrow rail on a smaller one. Hidden keeps it behind the menu button at every size. On a phone it is always behind the menu button.
- **Open Security.** The button Open Security goes to passkeys, devices and signing out.

A choice applies at once. The look is applied before the page first draws, so it does not flash the wrong one. A first visit always starts on Field Kit.

## Example

You read the Portal on a phone in the evening. You open Profile, press Amber BBS and then Large. The page changes at once, and the next time you open the app it still looks that way.

## When something goes wrong

Nothing here needs the server, so it works offline. If the browser cannot keep its storage, the choice lasts only until you close the page.

## See also

- [Settings](../web-screen/settings.md): the start page, Home tiles and menu editing
- [Security](../web-screen/security.md): passkeys, devices and signing out
