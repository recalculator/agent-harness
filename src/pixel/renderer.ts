// Canvas renderer for the pixel world. Draws at 1 world-pixel per canvas
// pixel; CSS scales the canvas by an integer factor with pixelated rendering.
import { BOOKS, NOTE_COLORS, ROLE_COLORS, ROOM_ACCENTS, SKIN, EYES, WORLD } from "../theme/palette";
import { AGENT_H, AGENT_W, ICONS, PLANT, agentFrames } from "../theme/sprites";
import { DECOR, DESK, DESKS, ROOM, WORLD_H, WORLD_W } from "../theme/rooms";
import type { RoomVisual, AgentMode } from "./visualState";
import type { Role } from "../types";

type Ctx = CanvasRenderingContext2D;

const px = (c: Ctx, x: number, y: number, w: number, h: number, color: string) => {
  c.fillStyle = color;
  c.fillRect(Math.round(x), Math.round(y), w, h);
};

function drawMap(c: Ctx, map: string[], x: number, y: number, colors: Record<string, string>) {
  for (let r = 0; r < map.length; r++) {
    const row = map[r];
    for (let i = 0; i < row.length; i++) {
      const col = colors[row[i]];
      if (col) px(c, x + i, y + r, 1, 1, col);
    }
  }
}

function agentColors(role: Role, dim: boolean): Record<string, string> {
  const rc = ROLE_COLORS[role];
  const m = (h: string) => (dim ? mix(h, WORLD.ground, 0.45) : h);
  return { k: m(WORLD.outline), h: m(rc.hair), s: m(SKIN), e: m(EYES), c: m(rc.shirt), C: m(rc.shade), a: m(rc.accessory) };
}

export function mix(a: string, b: string, t: number): string {
  const pa = parseInt(a.slice(1), 16), pb = parseInt(b.slice(1), 16);
  const ch = (s: number) => {
    const x = (pa >> s) & 255, y = (pb >> s) & 255;
    return Math.round(x + (y - x) * t);
  };
  return `#${((1 << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0)).toString(16).slice(1)}`;
}

function drawGround(c: Ctx) {
  px(c, 0, 0, WORLD_W, WORLD_H, WORLD.ground);
  for (let y = 3; y < WORLD_H; y += 7) {
    for (let x = (y * 3) % 11; x < WORLD_W; x += 11) px(c, x, y, 1, 1, WORLD.groundDot);
  }
  // Path along the doors.
  px(c, 0, ROOM.y + ROOM.h + 2, WORLD_W, 6, WORLD.path);
}

function drawDesk(c: Ctx, x: number, y: number, screen: "off" | "on" | "alert", frame: number, dim: boolean) {
  const d = (h: string) => (dim ? mix(h, WORLD.ground, 0.5) : h);
  // Monitor on the right side of the desk so the agent stays visible.
  px(c, x + 14, y - 8, 9, 7, d(WORLD.monitorFrame));
  const scr = screen === "on" ? WORLD.screenOn : screen === "alert" ? WORLD.screenAlert : WORLD.screenOff;
  px(c, x + 15, y - 7, 7, 5, d(scr));
  if (screen === "on") {
    // Scrolling "code" lines only while the agent is actually working.
    for (let i = 0; i < 2; i++) {
      const len = 1 + ((frame + i * 2) % 5);
      px(c, x + 16, y - 6 + i * 2, len, 1, WORLD.screenLine);
    }
  }
  px(c, x + 18, y - 1, 2, 1, d(WORLD.monitorFrame));
  // Desk top and front
  px(c, x, y, DESK.w, 2, d(WORLD.woodLight));
  px(c, x, y + 2, DESK.w, DESK.h - 2, d(WORLD.wood));
  px(c, x, y + DESK.h - 1, DESK.w, 1, d(WORLD.woodDark));
  px(c, x + 2, y + 4, DESK.w - 4, 1, d(WORLD.woodDark));
}

function drawBubble(c: Ctx, x: number, y: number, icon: string, color: string) {
  px(c, x, y, 9, 8, WORLD.outline);
  px(c, x + 1, y + 1, 7, 6, WORLD.bubble);
  px(c, x + 3, y + 8, 2, 1, WORLD.outline);
  const map = ICONS[icon];
  if (map) drawMap(c, map, x + 2, y + 2, { x: color });
}

function bubbleFor(mode: AgentMode, frame: number): { icon: string; color: string } | null {
  switch (mode) {
    case "working": return { icon: ["dot1", "dot2", "dots"][frame % 3], color: "#3a3646" };
    case "queued": return { icon: "clock", color: "#8a7f96" };
    case "question": return { icon: "question", color: "#6c58b4" };
    case "blocked": return { icon: "bang", color: "#c94a44" };
    case "done": return { icon: "check", color: "#3f8b4c" };
    case "paused": return { icon: "pause", color: "#b8862b" };
    default: return null;
  }
}

function drawRoom(c: Ctx, idx: number, v: RoomVisual, frame: number, hovered: boolean) {
  const ox = ROOM.xs[idx];
  const oy = ROOM.y;
  const acc = ROOM_ACCENTS[idx % ROOM_ACCENTS.length];
  const dim = !v.configured;
  const d = (h: string) => (dim ? mix(h, WORLD.ground, 0.55) : h);

  // Outline and shadow
  px(c, ox - 2, oy - 2, ROOM.w + 4, ROOM.h + 4, WORLD.outline);
  px(c, ox - 1, oy + ROOM.h + 2, ROOM.w + 3, 1, mix(WORLD.outline, WORLD.ground, 0.5));
  // Wall
  px(c, ox, oy, ROOM.w, ROOM.wallH, d(WORLD.wallTop));
  px(c, ox, oy + ROOM.wallH - 4, ROOM.w, 4, d(WORLD.wallShade));
  px(c, ox, oy + ROOM.wallH - 1, ROOM.w, 1, d(WORLD.wallTrim));
  // Floor tiles
  for (let ty = oy + ROOM.wallH; ty < oy + ROOM.h; ty += 6) {
    for (let tx = ox; tx < ox + ROOM.w; tx += 6) {
      const alt = ((tx - ox) / 6 + (ty - oy) / 6) % 2 === 0;
      px(c, tx, ty, Math.min(6, ox + ROOM.w - tx), Math.min(6, oy + ROOM.h - ty), d(alt ? acc.floorA : acc.floorB));
    }
  }
  // Door gap at the bottom
  px(c, ox + DECOR.door.x, oy + ROOM.h, DECOR.door.w, 2, d(acc.floorB));
  // Accent strip on wall
  px(c, ox, oy, ROOM.w, 2, d(acc.accent));

  // Window
  const w = DECOR.window;
  px(c, ox + w.x - 1, oy + w.y - 1, w.w + 2, w.h + 2, d(WORLD.wallTrim));
  px(c, ox + w.x, oy + w.y, w.w, w.h, d(WORLD.window));
  px(c, ox + w.x + 2, oy + w.y + 2, 6, 3, d(WORLD.windowLight));
  px(c, ox + w.x + w.w / 2, oy + w.y, 1, w.h, d(WORLD.wallTrim));
  // Clock
  px(c, ox + DECOR.clock.x, oy + DECOR.clock.y, 7, 7, d(WORLD.outline));
  px(c, ox + DECOR.clock.x + 1, oy + DECOR.clock.y + 1, 5, 5, d(WORLD.clock));
  px(c, ox + DECOR.clock.x + 3, oy + DECOR.clock.y + 2, 1, 2, d(WORLD.outline));
  px(c, ox + DECOR.clock.x + 3, oy + DECOR.clock.y + 3, 2, 1, d(WORLD.outline));

  // Task board: one sticky note per real task, colored by status.
  const b = DECOR.board;
  px(c, ox + b.x - 1, oy + b.y - 1, b.w + 2, b.h + 2, d(WORLD.boardFrame));
  px(c, ox + b.x, oy + b.y, b.w, b.h, d(WORLD.boardBg));
  v.notes.forEach((k, i) => {
    const col = i % 8, row = Math.floor(i / 8);
    const nx = ox + b.x + 2 + col * 6, ny = oy + b.y + 2 + row * 9;
    px(c, nx, ny, 5, 7, NOTE_COLORS[k] ?? NOTE_COLORS.queued);
    px(c, nx + 1, ny + 2, 3, 1, mix(NOTE_COLORS[k] ?? "#ffffff", "#000000", 0.25));
  });

  // Plants
  drawMap(c, PLANT, ox + DECOR.plantA.x, oy + DECOR.plantA.y, dimColors({ g: WORLD.plantLeaf, G: WORLD.plantLeafDark, p: WORLD.plantPot, P: mix(WORLD.plantPot, "#000000", 0.25) }, dim));
  drawMap(c, PLANT, ox + DECOR.plantB.x, oy + DECOR.plantB.y, dimColors({ g: WORLD.plantLeaf, G: WORLD.plantLeafDark, p: WORLD.plantPot, P: mix(WORLD.plantPot, "#000000", 0.25) }, dim));

  // Rugs, bookshelf, water cooler.
  const rug = DECOR.rug;
  px(c, ox + rug.x, oy + rug.y, rug.w, rug.h, d(mix(acc.accent, acc.floorA, 0.55)));
  px(c, ox + rug.x + 2, oy + rug.y + 2, rug.w - 4, rug.h - 4, d(mix(acc.accent, acc.floorA, 0.35)));
  const rf = DECOR.rugFront;
  px(c, ox + rf.x, oy + rf.y + rf.h - 3, rf.w, 1, d(mix(acc.floorB, "#000000", 0.08)));
  const sh = DECOR.shelf;
  px(c, ox + sh.x, oy + sh.y, sh.w, sh.h, d(WORLD.shelf));
  for (let row = 0; row < 3; row++) {
    px(c, ox + sh.x + 1, oy + sh.y + 1 + row * 7, sh.w - 2, 6, d(mix(WORLD.shelf, "#000000", 0.35)));
    for (let b = 0; b < 4; b++) {
      const hgt = 4 + ((b + row) % 2);
      px(c, ox + sh.x + 2 + b * 3, oy + sh.y + 7 + row * 7 - hgt, 2, hgt, d(BOOKS[(b + row * 2) % BOOKS.length]));
    }
  }
  const co = DECOR.cooler;
  px(c, ox + co.x, oy + co.y, 8, 4, d(WORLD.cooler));
  px(c, ox + co.x - 1, oy + co.y + 4, 10, 12, d(WORLD.coolerBody));
  px(c, ox + co.x + 3, oy + co.y + 7, 2, 2, d(WORLD.screenLine));

  if (!v.configured) {
    // Empty slot: dust specks and a large "+" floor marking.
    for (let i = 0; i < 18; i++) px(c, ox + ((i * 37) % ROOM.w), oy + ROOM.wallH + ((i * 53) % (ROOM.h - ROOM.wallH)), 1, 1, WORLD.dust);
    const cx = ox + ROOM.w / 2, cy = oy + 92;
    const plus = hovered ? acc.accent : mix(acc.accent, WORLD.ground, 0.4);
    px(c, cx - 9, cy - 2, 18, 4, plus);
    px(c, cx - 2, cy - 9, 4, 18, plus);
    return;
  }

  // Desks and agents. Agent drawn first so the desk covers its lower body.
  for (const spot of DESKS) {
    const av = v.agents[spot.role];
    const x = ox + spot.x, y = oy + spot.y;
    const working = av.mode === "working";
    const frames = agentFrames(spot.role);
    const f = working ? frames[frame % 2] : frames[0];
    const ax = x + 2, ay = y - AGENT_H + 4;
    // Chair back behind the agent.
    px(c, ax - 1, ay - 3, AGENT_W + 2, 9, d(WORLD.chair));
    px(c, ax, ay - 2, AGENT_W, 1, d(WORLD.chairLight));
    drawMap(c, f, ax, ay - 8, agentColors(spot.role, av.mode === "paused"));
    drawDesk(c, x, y, working ? "on" : av.mode === "blocked" ? "alert" : "off", frame, false);
    const bub = bubbleFor(av.mode, frame);
    if (bub) drawBubble(c, ax + 8, ay - 19, bub.icon, bub.color);
  }
}

function dimColors(m: Record<string, string>, dim: boolean) {
  if (!dim) return m;
  const out: Record<string, string> = {};
  for (const k of Object.keys(m)) out[k] = mix(m[k], WORLD.ground, 0.55);
  return out;
}

export function drawWorld(c: Ctx, rooms: RoomVisual[], frame: number, hovered: number | null) {
  c.imageSmoothingEnabled = false;
  drawGround(c);
  rooms.forEach((v, i) => drawRoom(c, i, v, frame, hovered === i));
}

/** Pixel rectangle (world coords) of each agent, for DOM hover targets. */
export function agentRect(roomIdx: number, role: Role) {
  const spot = DESKS.find((d) => d.role === role)!;
  const x = ROOM.xs[roomIdx] + spot.x;
  const y = ROOM.y + spot.y;
  return { x: x + 2, y: y - AGENT_H - 4, w: AGENT_W, h: AGENT_H + 4 };
}

/** A single agent on a small canvas (workspace header). */
export function drawAgentBadge(c: Ctx, role: Role, mode: AgentMode, frame: number) {
  c.imageSmoothingEnabled = false;
  c.clearRect(0, 0, c.canvas.width, c.canvas.height);
  const frames = agentFrames(role);
  drawMap(c, mode === "working" ? frames[frame % 2] : frames[0], 2, 10, agentColors(role, mode === "paused"));
  const bub = bubbleFor(mode, frame);
  if (bub) drawBubble(c, 9, 0, bub.icon, bub.color);
}
