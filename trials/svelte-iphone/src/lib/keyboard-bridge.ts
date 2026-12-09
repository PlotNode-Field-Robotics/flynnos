// iOS Safari only raises the on-screen keyboard when focus lands inside the user's tap.
// The palette is a lazy chunk, so its input exists a moment after the tap. To keep the
// keyboard up we focus a throwaway input synchronously in the tap, and hand focus to the
// palette's real input as soon as it mounts.

let bridge: HTMLInputElement | null = null;

export function raiseKeyboard(): void {
  if (bridge) return;
  const el = document.createElement("input");
  el.setAttribute("aria-hidden", "true");
  el.tabIndex = -1;
  el.style.position = "fixed"; // CSSOM, allowed under style-src 'self'
  el.style.top = "0";
  el.style.opacity = "0";
  el.style.fontSize = "16px"; // no zoom
  document.body.append(el);
  el.focus();
  bridge = el;
}

export function releaseKeyboard(): void {
  bridge?.remove();
  bridge = null;
}
