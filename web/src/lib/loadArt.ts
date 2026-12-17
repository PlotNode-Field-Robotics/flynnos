// The load-screen block art ("FLYNN OS"), 63 cells wide: ported unchanged from
// the old Mac PORTAL boot screen (BOOT_ART there). Plain box-drawing text.
export const BOOT_ART: readonly string[] = [
  '███████╗██╗  ██╗   ██╗███╗   ██╗███╗   ██╗     ██████╗ ███████╗',
  '██╔════╝██║  ╚██╗ ██╔╝████╗  ██║████╗  ██║    ██╔═══██╗██╔════╝',
  '█████╗  ██║   ╚████╔╝ ██╔██╗ ██║██╔██╗ ██║    ██║   ██║███████╗',
  '██╔══╝  ██║    ╚██╔╝  ██║╚██╗██║██║╚██╗██║    ██║   ██║╚════██║',
  '██║     ███████╗██║   ██║ ╚████║██║ ╚████║    ╚██████╔╝███████║',
  '╚═╝     ╚══════╝╚═╝   ╚═╝  ╚═══╝╚═╝  ╚═══╝     ╚═════╝ ╚══════╝',
];

/** The small line used when the screen is under 63 columns wide. */
export const BOOT_SMALL = 'FLYNN OS';

export const TAGLINE = 'ENTER THE GRID';
export const FOOTER = 'PLOTNODE FIELD ROBOTICS  ·  tap or any key to skip';

/** The tagline with a space after every letter and two for a gap, as the old screen drew it. */
export function spaced(text: string): string {
  return [...text].map((c) => (c === ' ' ? '  ' : `${c} `)).join('').trimEnd();
}
