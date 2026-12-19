// Room geometry and decoration placement, in world pixels. The renderer
// reads this; application logic never does.

export const WORLD_W = 404;
export const WORLD_H = 186;

export const ROOM = {
  w: 120,
  h: 150,
  y: 26,
  wallH: 30,
  xs: [12, 142, 272],
};

export type DeskSpot = { role: "orchestrator" | "builder" | "tester"; x: number; y: number };

// Desk positions relative to the room origin.
export const DESKS: DeskSpot[] = [
  { role: "orchestrator", x: 48, y: 50 },
  { role: "builder", x: 12, y: 100 },
  { role: "tester", x: 84, y: 100 },
];

export const DESK = { w: 24, h: 10 };

export const DECOR = {
  window: { x: 8, y: 7, w: 22, h: 14 },
  clock: { x: 37, y: 9 },
  board: { x: 62, y: 5, w: 50, h: 20 },
  plantA: { x: 4, y: 132 },
  plantB: { x: 108, y: 34 },
  door: { x: 50, w: 20 },
  rug: { x: 36, y: 38, w: 48, h: 28 },
  shelf: { x: 4, y: 34, w: 14, h: 22 },
  cooler: { x: 104, y: 120 },
  rugFront: { x: 6, y: 86, w: 108, h: 34 },
};
