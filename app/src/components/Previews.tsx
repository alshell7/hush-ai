// Small moving pictures in Settings: each shows what a setting does and follows it when it
// changes. A scene plays when it comes into view, when its setting changes and when you point at
// it, then it is a still picture: at rest every element is where its story ends (previews.css).
import { useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import type { RecordAuto } from "../lib/recordings";
import { useApp } from "../lib/store";
import { CalendarIcon, CheckIcon, ChatIcon, MicIcon, PowerIcon, VideoIcon } from "./Icons";
import { Mark, Mochi } from "./Mochi";
import "../previews.css";

/** Runs a scene for `seconds`: `play` starts it again, `box` watches whether it can be seen. */
function useScene(state: unknown, seconds: number, onSight = true) {
  const box = useRef<HTMLDivElement>(null);
  const seen = useRef(false);
  const timer = useRef(0);
  const frame = useRef(0);
  const [playing, setPlaying] = useState(false);

  const stop = () => {
    clearTimeout(timer.current);
    cancelAnimationFrame(frame.current);
    setPlaying(false);
  };
  const play = () => {
    stop();
    // Two frames without the animations, so the browser starts them over.
    frame.current = requestAnimationFrame(() => {
      frame.current = requestAnimationFrame(() => {
        setPlaying(true);
        timer.current = window.setTimeout(() => setPlaying(false), seconds * 1000);
      });
    });
  };

  useEffect(() => {
    const observer = new IntersectionObserver(
      ([entry]) => {
        seen.current = entry.isIntersecting;
        if (!entry.isIntersecting) stop();
        else if (onSight) play();
      },
      { threshold: 0.7 },
    );
    if (box.current) observer.observe(box.current);
    return () => {
      observer.disconnect();
      clearTimeout(timer.current);
      cancelAnimationFrame(frame.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const first = useRef(true);
  useEffect(() => {
    if (first.current) first.current = false;
    else if (seen.current) play();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [state]);

  return { box, playing, play };
}

function Stage({ state, seconds, height, children }: { state: string | boolean; seconds: number; height: number; children: ReactNode }) {
  const { box, playing, play } = useScene(state, seconds);
  return (
    <div ref={box} className="pv mt-3" data-run={playing} data-state={String(state)} style={{ height }} onMouseEnter={() => !playing && play()} aria-hidden>
      {children}
    </div>
  );
}

const at = (vars: Record<string, number | string>) => vars as CSSProperties;

function Cursor({ className }: { className: string }) {
  return (
    <svg className={`pv-cursor ${className}`} width="13" height="15" viewBox="0 0 13 15">
      <path d="M1.5 1.2 11.4 9 7 9.6 9.3 13.6 7.2 14.4 5.2 10.3 1.9 13Z" fill="#1e1b18" stroke="#fff" strokeWidth="1.1" strokeLinejoin="round" />
    </svg>
  );
}

/** A computer with a call on it, with the system's bar where this system has it. */
function Screen({ mac, call = true, children }: { mac: boolean; call?: boolean; children?: ReactNode }) {
  return (
    <div className="pv-screen" data-mac={mac}>
      <span className="pv-bar" />
      {call && (
        <span className="pv-window">
          <i style={{ background: "var(--h-peach)" }} />
          <i style={{ background: "var(--h-aqua)" }} />
        </span>
      )}
      {children}
    </div>
  );
}

function MiniIsland() {
  return (
    <span className="pv-island">
      <Mark size={11} />
      <b />
      <b className="pv-lit" />
      <b className="pv-lit" />
    </span>
  );
}

const OVERLAYS = [
  { value: "notch", label: "Notch", detail: "Point at the top" },
  { value: "widget", label: "Tray widget", detail: "Click its icon" },
] as const;

type Overlay = (typeof OVERLAYS)[number]["value"];

function OverlayCard({ kind, active, onChoose }: { kind: (typeof OVERLAYS)[number]; active: boolean; onChoose: () => void }) {
  const mac = useApp((s) => s.platform) === "macos";
  const { box, playing, play } = useScene(active, 5, active);
  return (
    <button role="radio" aria-checked={active} aria-label={kind.label} onClick={onChoose} onMouseEnter={() => !playing && play()} className="pv-choice">
      <div ref={box} className="pv" data-run={playing} data-state={kind.value} style={{ height: 100 }} aria-hidden>
        <Screen mac={mac}>
          {kind.value === "notch" ? (
            <>
              <MiniIsland />
              <Cursor className="pv-to-notch" />
            </>
          ) : (
            <>
              <span className="pv-tray">
                <Mark size={9} />
              </span>
              <span className="pv-widget">
                <span>
                  <Mochi size={15} breathe={false} />
                  <b className="pv-lit" />
                </span>
                <span>
                  <em />
                  <b className="pv-lit" />
                </span>
                <span>
                  <em />
                  <b />
                </span>
              </span>
              <Cursor className="pv-to-tray" />
            </>
          )}
        </Screen>
      </div>
      <span className="flex items-start justify-between gap-2 px-1.5 pb-1 pt-2">
        <span className="min-w-0">
          <span className="block text-[13px] font-[600]">{kind.label}</span>
          <span className="block text-[12px] leading-snug text-muted">{kind.detail}</span>
        </span>
        <span className="pv-check" data-on={active}>
          <CheckIcon size={11} strokeWidth={3} />
        </span>
      </span>
    </button>
  );
}

/** Notch or tray widget, chosen by its picture. */
export function OverlayChoice({ value, onChange }: { value: Overlay; onChange: (value: Overlay) => void }) {
  return (
    <div role="radiogroup" aria-label="Show Hush as" className="mt-3 grid grid-cols-2 gap-2">
      {OVERLAYS.map((kind) => (
        <OverlayCard key={kind.value} kind={kind} active={value === kind.value} onChoose={() => onChange(kind.value)} />
      ))}
    </div>
  );
}

/** Open at login: Hush is ready before the call, or has to be remembered. */
export function LoginPreview({ on }: { on: boolean }) {
  const steps = [
    { icon: <PowerIcon size={17} />, text: "You log in" },
    { icon: <Mochi size={30} mood={on ? "happy" : "sleep"} breathe={false} />, text: on ? "Hush waits" : "Hush is closed" },
    { icon: <VideoIcon size={17} />, text: on ? "Your call is clear" : "Open Hush first" },
  ];
  return (
    <Stage state={on} seconds={3} height={92}>
      <div className="pv-steps">
        <span className="pv-rail">
          <i />
        </span>
        {steps.map((step, i) => (
          <span key={i} className="pv-step" data-dim={!on && i > 0} style={at({ "--i": i })}>
            <span className="pv-disc">{step.icon}</span>
            <span className="pv-caption">{step.text}</span>
          </span>
        ))}
      </div>
    </Stage>
  );
}

/** Hide from screen sharing: your screen beside what the others get. */
export function SharingPreview({ hidden }: { hidden: boolean }) {
  const mac = useApp((s) => s.platform) === "macos";
  return (
    <Stage state={hidden} seconds={2.4} height={118}>
      <div className="grid h-full grid-cols-2 gap-3 px-3 pt-3">
        {["You see", "They see"].map((who, i) => (
          <div key={who} className="flex flex-col items-center">
            <div className="h-[74px] w-full">
              <Screen mac={mac}>
                <span className="pv-shared" data-hidden={hidden && i === 1}>
                  <MiniIsland />
                </span>
                {i === 1 && <span className="pv-sweep" />}
              </Screen>
            </div>
            <span className="pv-caption mt-1.5">{who}</span>
          </div>
        ))}
      </div>
    </Stage>
  );
}

const CALLS = [
  { x: 0.04, w: 0.25, planned: true },
  { x: 0.36, w: 0.2, planned: false },
  { x: 0.63, w: 0.33, planned: true },
];
const HEIGHTS = [0.35, 0.7, 0.45, 0.95, 0.6, 0.3, 0.8, 0.5, 0.9, 0.4, 0.65, 0.3, 0.75, 0.55];

/** Record by itself: a day with two planned calls and one that just happens. */
export function RecordPreview({ auto }: { auto: RecordAuto }) {
  return (
    <Stage state={auto} seconds={4.4} height={94}>
      <div className="absolute inset-x-3 top-3">
        <div className="relative h-[52px]">
          {CALLS.map((call, i) => {
            const recorded = auto === "calls" || (auto === "meetings" && call.planned);
            const bars = HEIGHTS.slice(0, Math.round(call.w * 40)).map((h, j) => <i key={j} style={{ height: `${h * 100}%` }} />);
            return (
              <span key={i} className="pv-call" data-on={recorded} style={at({ "--x": call.x, "--w": call.w })}>
                <span className="pv-wave">{bars}</span>
                <span className="pv-wave pv-recorded">{bars}</span>
                <span className="pv-red" />
              </span>
            );
          })}
          <span className="pv-head">
            <i />
          </span>
        </div>
        <div className="relative mt-1.5 h-4">
          {CALLS.map((call, i) => (
            <span key={i} className="pv-caption absolute flex items-center gap-1 whitespace-nowrap" style={{ left: `${call.x * 100}%` }}>
              {call.planned ? <CalendarIcon size={11} /> : <ChatIcon size={11} />} {call.planned ? "Meeting" : "Quick call"}
            </span>
          ))}
        </div>
      </div>
    </Stage>
  );
}

/** Microphone only when needed: a call comes and goes, and the microphone light with it. */
export function MicPreview({ onDemand }: { onDemand: boolean }) {
  const mac = useApp((s) => s.platform) === "macos";
  return (
    <Stage state={onDemand} seconds={12} height={118}>
      <div className="flex h-full items-center gap-4 px-4">
        <div className="h-[88px] w-[158px]">
          <Screen mac={mac} call={false}>
            <span className="pv-light">
              <MicIcon size={7} strokeWidth={3} />
            </span>
            <span className="pv-window pv-visit">
              <i style={{ background: "var(--h-peach)" }} />
              <i style={{ background: "var(--h-aqua)" }} />
            </span>
          </Screen>
        </div>
        <div className="flex flex-1 flex-col items-center gap-2">
          <span className="relative h-[46px] w-[46px]">
            <span className="pv-closed absolute inset-0">
              <Mochi size={46} mood="sleep" breathe={false} />
            </span>
            <span className="pv-open absolute inset-0">
              <Mochi size={46} mood="happy" breathe={false} />
            </span>
          </span>
          <span className="relative h-[22px] w-full">
            <span className="pv-pill pv-closed">Microphone off</span>
            <span className="pv-pill pv-open">
              <span className="pv-orange" /> Microphone on
            </span>
          </span>
        </div>
      </div>
    </Stage>
  );
}

const DOTS = [0, 1, 2, 3, 4, 5, 6, 7];

/** Remove speaker echo: your voice (coral) passes, theirs from the speakers (teal) does not. */
export function EchoPreview({ on }: { on: boolean }) {
  return (
    <Stage state={on} seconds={7.2} height={102}>
      <div className="pv-flow">
        {DOTS.map((i) => (
          <span key={i} className="pv-dot" data-echo={i % 2 === 1} style={at({ "--p": (i + 0.5) / DOTS.length })}>
            <i />
          </span>
        ))}
      </div>
      <span className="pv-end left-3">
        <span className="pv-disc">
          <MicIcon size={18} />
        </span>
        <span className="pv-caption">
          <b className="text-coral">You</b> + <b className="text-teal">speakers</b>
        </span>
      </span>
      <span className="pv-end left-1/2 -translate-x-1/2">
        <span className="pv-disc" style={{ width: 48, height: 48 }}>
          <Mochi size={36} mood={on ? "happy" : "sleep"} breathe={false} />
        </span>
      </span>
      <span className="pv-end right-3">
        <span className="pv-disc">
          <ChatIcon size={17} />
        </span>
        <span className="pv-caption">
          {on ? (
            <>
              Only <b className="text-coral">you</b>
            </>
          ) : (
            <>
              <b className="text-coral">You</b> + <b className="text-teal">their echo</b>
            </>
          )}
        </span>
      </span>
    </Stage>
  );
}
