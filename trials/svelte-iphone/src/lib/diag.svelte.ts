// Visible diagnostics for the manual device checks: CSP violations seen by the page
// and the time to first screen. Shown on the Home view.

export const diag = $state({
  violations: 0,
  last: "",
  firstScreenMs: null as number | null,
});

export function startDiag(): void {
  document.addEventListener("securitypolicyviolation", (e) => {
    diag.violations += 1;
    diag.last = `${e.violatedDirective} blocked ${e.blockedURI || "inline"}`;
  });
}

export function markFirstScreen(): void {
  // Two frames after mount: the first paint of the first screen.
  requestAnimationFrame(() =>
    requestAnimationFrame(() => {
      diag.firstScreenMs = Math.round(performance.now());
    }),
  );
}
