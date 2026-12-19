// All colors used by the pixel world. Swap this file to re-theme the rooms
// (e.g. a clubhouse) without touching application logic.

export const WORLD = {
  ground: "#2a2433",
  groundDot: "#332c3e",
  path: "#3b3346",
  outline: "#1d1824",
  wallTop: "#efe3cf",
  wallShade: "#d9cab1",
  wallTrim: "#b39b7d",
  wood: "#a8683f",
  woodLight: "#c98852",
  woodDark: "#7d4a2c",
  monitorFrame: "#3a3646",
  screenOff: "#262433",
  screenOn: "#9ae6d8",
  screenLine: "#4fb7a5",
  screenAlert: "#f08a7c",
  window: "#9fd0ee",
  windowLight: "#d4ecfa",
  boardBg: "#f4efe6",
  boardFrame: "#8a6a4f",
  plantPot: "#b5653f",
  plantLeaf: "#5fa36a",
  plantLeafDark: "#3f7b4c",
  clock: "#fdf7ea",
  dust: "#4a4152",
  bubble: "#fffaf0",
  chair: "#4a4256",
  chairLight: "#6a607a",
  shelf: "#8a5a3a",
  cooler: "#cfe6f5",
  coolerBody: "#e9e4dc",
};

export const BOOKS = ["#d9534f", "#6c86d9", "#f2c94c", "#5fa36a", "#8a74d6"];

// One accent per slot: floor tiles, name plate, highlights.
export const ROOM_ACCENTS = [
  { floorA: "#e9c9a0", floorB: "#e0bb8d", accent: "#e8954a", name: "amber" },
  { floorA: "#c9d9c3", floorB: "#bcceb5", accent: "#5fa36a", name: "sage" },
  { floorA: "#cbd3e6", floorB: "#bdc6dc", accent: "#6c86d9", name: "slate" },
];

export const ROLE_COLORS = {
  orchestrator: { shirt: "#8a74d6", shade: "#6c58b4", accessory: "#2f2a3a", hair: "#3b2a2a" },
  builder: { shirt: "#e8954a", shade: "#c4733a", accessory: "#f2c94c", hair: "#5a3b26" },
  tester: { shirt: "#3fae9b", shade: "#2e8a7a", accessory: "#d8eefc", hair: "#2b2b38" },
} as const;

export const SKIN = "#f1c7a0";
export const EYES = "#2b2333";

// Sticky notes on the task board, keyed by task status group.
export const NOTE_COLORS: Record<string, string> = {
  passed: "#7ccf8a",
  active: "#f6d365",
  failing: "#f08a7c",
  blocked: "#c75b5b",
  queued: "#fdf7ea",
  draft: "#d8d2c8",
};

// UI status colors (DOM).
export const STATUS_COLORS: Record<string, string> = {
  running: "#4fb7a5",
  working: "#4fb7a5",
  idle: "#9a92a6",
  paused: "#d9a441",
  blocked: "#d9534f",
  finished: "#5fa36a",
  interrupted: "#d9813b",
  waiting: "#8a74d6",
};
