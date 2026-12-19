import { useEffect, useMemo, useRef, useState } from "react";
import type { Dashboard as DashboardData, Role, SlotSummary } from "../types";
import { deriveRoom } from "../pixel/visualState";
import { agentRect, drawWorld } from "../pixel/renderer";
import { ROOM, WORLD_H, WORLD_W } from "../theme/rooms";
import { ROOM_ACCENTS } from "../theme/palette";
import { PROJECT_STATE_LABEL, ROLE_DESCRIPTION, ROLE_LABEL, waitingLabel } from "../theme/labels";
import { clockTime, timeAgo } from "./common";

const ROLES: Role[] = ["orchestrator", "builder", "tester"];
const FPS = 4;

export function Dashboard({ data, onOpen, onSetup }: { data: DashboardData; onOpen: (projectId: string) => void; onSetup: (slot: number) => void }) {
  const wrap = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const [scale, setScale] = useState(3);
  const [hovered, setHovered] = useState<number | null>(null);
  const rooms = useMemo(() => data.slots.map(deriveRoom), [data.slots]);
  const animated = rooms.some((r) => r.animated);
  const names = useMemo(() => Object.fromEntries(data.slots.filter(Boolean).map((s) => [s!.project.id, s!.project.name])), [data.slots]);

  useEffect(() => {
    const el = wrap.current;
    if (!el) return;
    const ro = new ResizeObserver(() => {
      const w = el.clientWidth - 16;
      const h = el.clientHeight - 150;
      setScale(Math.max(2, Math.min(5, Math.floor(Math.min(w / WORLD_W, h / WORLD_H)))));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Draw once per state change; animate only while some agent is really working.
  useEffect(() => {
    const c = canvas.current?.getContext("2d");
    if (!c) return;
    let frame = 0;
    drawWorld(c, rooms, frame, hovered);
    if (!animated) return;
    const t = setInterval(() => {
      frame++;
      drawWorld(c, rooms, frame, hovered);
    }, 1000 / FPS);
    return () => clearInterval(t);
  }, [rooms, animated, hovered]);

  const s = scale;
  return (
    <div className="dashboard" ref={wrap}>
      <div className="world" style={{ width: WORLD_W * s, height: WORLD_H * s }}>
        <canvas ref={canvas} width={WORLD_W} height={WORLD_H} style={{ width: WORLD_W * s, height: WORLD_H * s }} className="pixel-canvas" aria-hidden />
        {data.slots.map((slot, i) => {
          const x = ROOM.xs[i] * s;
          const accent = ROOM_ACCENTS[i].accent;
          return (
            <div key={i}>
              <div className="room-plate" style={{ left: x, top: (ROOM.y - 21) * s, width: ROOM.w * s }}>
                <span className="plate pixel" style={{ borderColor: accent }}>
                  <span className="plate-dot" style={{ background: accent }} />
                  {slot ? slot.project.name : `Slot ${i + 1}`}
                </span>
                {slot && <StateChip slot={slot} />}
              </div>
              <button
                className={`room-hit ${slot ? "" : "room-empty"}`}
                style={{ left: x, top: ROOM.y * s, width: ROOM.w * s, height: ROOM.h * s, ["--accent" as any]: accent }}
                onMouseEnter={() => setHovered(i)}
                onMouseLeave={() => setHovered(null)}
                onClick={() => (slot ? onOpen(slot.project.id) : onSetup(i))}
                aria-label={slot ? `Open ${slot.project.name}` : `Set up project in slot ${i + 1}`}
                data-testid={`room-${i}`}
              >
                {!slot && (
                  <span className="empty-cta">
                    <span className="pixel">Empty room</span>
                    <span>Click to choose a project folder</span>
                  </span>
                )}
              </button>
              {slot &&
                ROLES.map((role) => {
                  const r = agentRect(i, role);
                  const av = rooms[i].agents[role];
                  return (
                    <div
                      key={role}
                      className="agent-hit"
                      style={{ left: r.x * s, top: r.y * s, width: r.w * s, height: r.h * s }}
                      data-tip={`${ROLE_LABEL[role]} · ${av.tooltip}`}
                      title={`${ROLE_LABEL[role]}: ${av.tooltip}\n${ROLE_DESCRIPTION[role]}`}
                      onClick={() => onOpen(slot.project.id)}
                    >
                      <span className="agent-tag pixel">{ROLE_LABEL[role]}</span>
                    </div>
                  );
                })}
            </div>
          );
        })}
      </div>
      <div className="room-cards" style={{ width: WORLD_W * s }}>
        {data.slots.map((slot, i) => (
          <div key={i} className="room-card-slot" style={{ left: ROOM.xs[i] * s, width: ROOM.w * s }}>
            {slot ? <RoomCard slot={slot} names={names} onOpen={() => onOpen(slot.project.id)} /> : <EmptyCard onSetup={() => onSetup(i)} />}
          </div>
        ))}
      </div>
      <ActivityFeed data={data} names={names} />
    </div>
  );
}

function StateChip({ slot }: { slot: SlotSummary }) {
  const st = slot.project.state;
  const working = !!slot.active_run || slot.orchestrator_busy;
  const label = working && st !== "paused" ? "Working" : PROJECT_STATE_LABEL[st];
  const tone = working ? "working" : st;
  return <span className={`state-chip state-${tone}`}>{label}</span>;
}

function RoomCard({ slot, names, onOpen }: { slot: SlotSummary; names: Record<string, string>; onOpen: () => void }) {
  const p = slot.project;
  const wait = waitingLabel(slot.waiting, names);
  const run = slot.active_run;
  const activity = slot.orchestrator_busy
    ? "Lead is writing a reply"
    : run?.activity ?? (slot.orchestrator_queued ? "Lead is waiting for the local model" : null);
  const pct = slot.total_tasks ? (slot.passed_tasks / slot.total_tasks) * 100 : 0;
  const last = slot.recent[slot.recent.length - 1];
  return (
    <button className="room-card" onClick={onOpen} data-testid={`room-card-${p.slot}`}>
      <div className="rc-task">
        {slot.current_task ? (
          <>
            <span className="rc-key">{slot.current_task.key}</span> {slot.current_task.title}
          </>
        ) : slot.prd_version === 0 ? (
          "No PRD yet. Open to describe your idea."
        ) : slot.total_tasks === 0 ? (
          "PRD drafted; no tasks yet."
        ) : p.state === "finished" ? (
          "Scope complete."
        ) : (
          "No task in progress."
        )}
      </div>
      {activity && <div className="rc-activity live">{activity}</div>}
      {!activity && wait && <div className="rc-activity">{wait}</div>}
      {p.state === "blocked" && p.blocked_reason && <div className="rc-blocked">Blocked: {p.blocked_reason}</div>}
      {p.state === "interrupted" && <div className="rc-blocked">Interrupted: open to review and resume</div>}
      {slot.open_questions > 0 && <div className="rc-question">{slot.open_questions} question{slot.open_questions > 1 ? "s" : ""} for you</div>}
      {slot.total_tasks > 0 && (
        <div className="rc-progress" title={`${slot.passed_tasks} of ${slot.total_tasks} tasks passed validation`}>
          <div className="bar">
            <div className="bar-fill" style={{ width: `${pct}%` }} />
          </div>
          <span>
            {slot.passed_tasks}/{slot.total_tasks} passed
          </span>
        </div>
      )}
      {last && (
        <div className="rc-last" title={last.text}>
          {timeAgo(last.ts)} · {last.text}
        </div>
      )}
    </button>
  );
}

function EmptyCard({ onSetup }: { onSetup: () => void }) {
  return (
    <button className="room-card room-card-empty" onClick={onSetup}>
      <div className="rc-task">Free slot</div>
      <div className="rc-activity">Pick a local folder (existing repo or a new empty folder) and give it a name.</div>
    </button>
  );
}

function ActivityFeed({ data, names }: { data: DashboardData; names: Record<string, string> }) {
  const [open, setOpen] = useState(true);
  const items = [...data.activity].reverse().slice(0, 30);
  return (
    <div className={`activity-feed ${open ? "" : "collapsed"}`}>
      <button className="feed-head" onClick={() => setOpen(!open)}>
        <span className="pixel">Activity</span>
        <span>{open ? "▾" : "▸"}</span>
      </button>
      {open && (
        <ul>
          {items.length === 0 && <li className="muted">Nothing has happened yet.</li>}
          {items.map((a) => (
            <li key={a.id} className={`lvl-${a.level}`}>
              <span className="feed-time">{clockTime(a.ts)}</span>
              {a.project_id && <span className="feed-proj">{names[a.project_id] ?? "removed"}</span>}
              <span>{a.text}</span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
