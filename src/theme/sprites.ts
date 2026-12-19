// Original pixel sprites, drawn as character maps. Each character is a
// palette key; "." is transparent. Swap these to re-theme characters.

// Seated agent, head and torso (12 x 12). Legs are hidden behind the desk.
const AGENT_BASE = [
  "...kkkkkk...",
  "..khhhhhhk..",
  "..khsssshk..",
  "..ksessesk..",
  "..kssssssk..",
  "...kssssk...",
  ".kcccccccck.",
  "kcccccccccck",
  "kcCccccccCck",
  "kcCccccccCck",
  "ksskcccckssk",
  ".kk.kkkk.kk.",
];

// Typing frame: hands lifted one row.
const AGENT_TYPING = AGENT_BASE.map((row, i) => {
  if (i === 9) return "ksskcccckssk";
  if (i === 10) return "kcCkkkkkkCck";
  return row;
});

function overlay(base: string[], patches: Record<number, string>): string[] {
  return base.map((row, i) => {
    const p = patches[i];
    if (!p) return row;
    return row.split("").map((ch, x) => (p[x] && p[x] !== " " ? p[x] : ch)).join("");
  });
}

// Role accessories: headset (lead), cap (builder), glasses (tester).
const ACCESSORY: Record<string, Record<number, string>> = {
  orchestrator: { 2: " a       a  ", 3: " a          ", 4: " a          ", 5: "  aa        " },
  builder: { 0: "..aaaaaaaa..", 1: ".aaaaaaaaaa." },
  tester: { 3: "  kaeaaeak  " },
};

export function agentFrames(role: string): string[][] {
  const acc = ACCESSORY[role] ?? {};
  return [overlay(AGENT_BASE, acc), overlay(AGENT_TYPING, acc)];
}

export const AGENT_W = 12;
export const AGENT_H = 12;

// Small icons drawn inside speech bubbles (5 x 5).
export const ICONS: Record<string, string[]> = {
  dots: ["     ", "     ", "x x x", "     ", "     "],
  dot1: ["     ", "     ", "x    ", "     ", "     "],
  dot2: ["     ", "     ", "x x  ", "     ", "     "],
  bang: ["  x  ", "  x  ", "  x  ", "     ", "  x  "],
  check: ["    x", "   x ", "x x  ", " x   ", "     "],
  pause: [" x x ", " x x ", " x x ", " x x ", "     "],
  question: [" xxx ", "    x", "  xx ", "     ", "  x  "],
  clock: [" xxx ", "x x x", "x xxx", "x   x", " xxx "],
};

export const PLANT = [
  "..gg.g..",
  ".gGgggg.",
  "gggGgGgg",
  ".gGgggG.",
  "..gggg..",
  "..pppp..",
  "..pPPp..",
  "..pppp..",
];
