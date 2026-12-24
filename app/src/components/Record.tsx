// Recording a meeting: the button, the running time, and the note to tell the others.
import { AnimatePresence, motion } from "motion/react";
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { recordings, setRecordings, timecode, useRecordings, withNotice } from "../lib/recordings";
import { saveSettings } from "../lib/store";
import { useVisible } from "../lib/time";
import { CheckIcon, StopIcon } from "./Icons";
import { Mochi } from "./Mochi";

/** The running time, once a second while someone can see it. */
export function RecordTime({ className = "" }: { className?: string }) {
  const started = useRecordings((s) => s.recorder.id);
  const visible = useVisible();
  const [, tick] = useState(0);
  useEffect(() => {
    if (!started || !visible) return;
    const timer = setInterval(() => tick((n) => n + 1), 1000);
    return () => clearInterval(timer);
  }, [started, visible]);
  return <span className={`tabular-nums ${className}`}>{started ? timecode(Date.now() - started) : "0:00"}</span>;
}

export function RecordDot({ size = 8 }: { size?: number }) {
  return <span className="inline-block shrink-0 rounded-full bg-[#e5484d]" style={{ width: size, height: size, boxShadow: "0 0 0 3px rgba(229,72,77,.18)" }} />;
}

/** Record, or stop and show the time. */
export function RecordButton({ size = "md" }: { size?: "sm" | "md" }) {
  const on = useRecordings((s) => s.recorder.on);
  const small = size === "sm" ? "btn-sm" : "";
  return on ? (
    <button className={`btn ${small} shrink-0 bg-[#fdecea] text-[#b3353a] hover:bg-[#fbdedb]`} onClick={() => recordings.stop()} aria-label="Stop recording">
      <StopIcon size={14} /> <RecordTime />
    </button>
  ) : (
    <button className={`btn btn-soft ${small} shrink-0`} onClick={() => withNotice(() => recordings.start())}>
      <RecordDot size={9} /> Record
    </button>
  );
}

/** Whose voice Hush hears so far, so nobody finds out after the meeting. */
export function RecordHeard() {
  const recorder = useRecordings((s) => s.recorder);
  const side = (label: string, heard: boolean) => (
    <span className={`inline-flex items-center gap-1 ${heard ? "text-green" : "text-muted"}`}>
      {heard ? <CheckIcon size={12} /> : <span className="h-1.5 w-1.5 rounded-full bg-current opacity-50" />} {label}
    </span>
  );
  return (
    <span className="inline-flex items-center gap-2.5">
      {side("You", recorder.me)}
      {recorder.theirsPossible ? side("Them", recorder.them) : <span className="text-amber">Only you: the call does not use Hush AI Speaker</span>}
    </span>
  );
}

/** Asked once: recording people is a matter of trust, and in many places of law. */
export function RecordAsk() {
  const ask = useRecordings((s) => s.ask);
  const close = () => setRecordings({ ask: null });
  useEffect(() => {
    if (!ask) return;
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopImmediatePropagation();
      close();
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, [ask]);
  return createPortal(
    <AnimatePresence>
      {ask && (
        <motion.div className="fixed inset-0 z-50 grid place-items-center p-6" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
          <div className="absolute inset-0 bg-[rgba(30,27,24,.26)]" onClick={close} />
          <motion.div
            role="alertdialog"
            aria-label="Before you record"
            className="sheet relative w-full max-w-[420px] p-6 text-center"
            initial={{ opacity: 0, y: 14, scale: 0.97 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 8, scale: 0.98 }}
            transition={{ type: "spring", stiffness: 380, damping: 32 }}
          >
            <div className="mx-auto mb-3 w-fit">
              <Mochi size={58} mood="happy" breathe={false} />
            </div>
            <h2 className="text-[18px] font-[650] tracking-[-0.02em]">Tell the others first</h2>
            <p className="mx-auto mt-1.5 max-w-[330px] text-[14px] leading-snug text-ink-2">
              Hush records your voice and theirs. In many places everyone on a call must know, and agree. A short “Is it OK if I record?” is enough.
            </p>
            <p className="mt-2 text-[12px] text-muted">Recordings stay on this computer.</p>
            <div className="mt-5 flex justify-center gap-2">
              <button className="btn btn-ghost" onClick={close}>
                Not now
              </button>
              <button
                autoFocus
                className="btn btn-primary"
                onClick={() => {
                  const go = ask;
                  close();
                  saveSettings({ recordNotice: true }).then(go);
                }}
              >
                I will tell them
              </button>
            </div>
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  );
}
