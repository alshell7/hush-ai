// Add an API key: Gemini for Live Translate, Gemini or OpenAI for recordings. Like the calendar popup: open the page, copy, and
// Hush notices the key on the clipboard when you come back, checks it, keeps it.
import { createPortal } from "react-dom";
import { AnimatePresence, motion } from "motion/react";
import { useCallback, useEffect, useRef, useState } from "react";
import { clipboardText, features, GEMINI_KEY_PATTERN, setFeatures, useFeatures } from "../lib/features";
import { OPENAI_KEY_PATTERN, recordings, SERVICES, setRecordings, useRecordings, type Service } from "../lib/recordings";
import { Spinner } from "./Controls";
import { CheckIcon, CloseIcon, CopyIcon, ExternalIcon, KeyIcon, LockIcon, NotesIcon, TranslateIcon } from "./Icons";

type State = { kind: "waiting" } | { kind: "checking" } | { kind: "saved" } | { kind: "error"; message: string };

/** What the key is for changes the words, not the key. */
type Use = "translate" | "recordings";

const PAGES: Record<Service, { open: string; create: string; pattern: RegExp; cost: string }> = {
  google: { open: "Open Google AI Studio and sign in", create: "Create API key", pattern: GEMINI_KEY_PATTERN, cost: "Google offers a free tier. Usage and data terms are Google's, shown in AI Studio." },
  openAi: { open: "Open OpenAI's API keys and sign in", create: "Create new secret key", pattern: OPENAI_KEY_PATTERN, cost: "OpenAI needs a little credit on your API account. A ChatGPT plan does not include it." },
};

export function GeminiKeyConnect(props: { open: boolean; onClose: () => void }) {
  return <KeyConnect service="google" use="translate" {...props} />;
}

export function KeyConnect({ open, onClose, service, use }: { open: boolean; onClose: () => void; service: Service; use: Use }) {
  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div className="fixed inset-0 z-40 grid place-items-center p-5" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
          <div className="absolute inset-0 bg-[rgba(30,27,24,.24)]" onClick={onClose} />
          <motion.div
            role="dialog"
            aria-label={`Add your ${SERVICES[service].name} API key`}
            initial={{ opacity: 0, y: 18, scale: 0.96 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 10, scale: 0.98 }}
            transition={{ type: "spring", stiffness: 360, damping: 30 }}
            className="sheet relative w-full max-w-[560px] overflow-hidden p-6"
          >
            <div className="pointer-events-none absolute -right-20 -top-24 h-56 w-56 rounded-full opacity-60 blur-3xl" style={{ background: "var(--h-opal)" }} />
            <Body onClose={onClose} service={service} use={use} />
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  );
}

function Body({ onClose, service, use }: { onClose: () => void; service: Service; use: Use }) {
  const [state, setState] = useState<State>({ kind: "waiting" });
  // Changing the key: the old one may still be on the clipboard.
  const google = useFeatures((s) => (s.translate?.hasKey ? s.translate.keyHint : null));
  const openAi = useRecordings((s) => s.openaiHint);
  const current = service === "google" ? google : openAi;
  const name = SERVICES[service].name;
  const page = PAGES[service];
  const [replacing] = useState(current);
  const [manual, setManual] = useState("");
  const tried = useRef(new Set<string>());

  const check = useCallback(
    async (key: string) => {
      const clean = key.trim();
      if (!clean) return;
      tried.current.add(clean);
      setState({ kind: "checking" });
      try {
        if (service === "google") setFeatures({ translate: await features.translateSetKey(clean) });
        else {
          await recordings.openaiSetKey(clean);
          setRecordings({ openaiHint: clean.slice(-4) });
        }
        setState({ kind: "saved" });
        setTimeout(onClose, 1100);
      } catch (e) {
        setState({ kind: "error", message: String(e) });
      }
    },
    [onClose, service],
  );

  // The clipboard is read only while this popup is open, and only a key is used.
  const look = useCallback(async () => {
    if (document.visibilityState !== "visible") return;
    const text = (await clipboardText())?.trim();
    if (replacing && text?.endsWith(replacing)) return;
    if (text && page.pattern.test(text) && !tried.current.has(text)) check(text);
  }, [check, replacing, page]);

  useEffect(() => {
    look();
    window.addEventListener("focus", look);
    document.addEventListener("visibilitychange", look);
    // Before the settings panel below hears it: Escape closes only this popup.
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopImmediatePropagation();
      onClose();
    };
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("focus", look);
      document.removeEventListener("visibilitychange", look);
      window.removeEventListener("keydown", key, true);
    };
  }, [look, onClose]);

  return (
    <div className="relative space-y-4">
      <div className="flex items-start justify-between gap-4">
        <div className="flex items-center gap-3">
          <span className="grid h-11 w-11 place-items-center rounded-2xl bg-white" style={{ boxShadow: "inset 0 0 0 1px var(--h-line)" }}>
            {use === "translate" ? <TranslateIcon size={21} /> : <NotesIcon size={21} />}
          </span>
          <div>
            <h2 className="text-[18px] font-[650] leading-tight tracking-[-0.02em]">{replacing ? `Change your ${name} API key` : use === "translate" ? "Set up Live Translate" : "Set up transcripts"}</h2>
            <div className="text-[12px] text-muted">{replacing ? `The key that ends in ${replacing} stays until the new one works` : `With your own ${service === "google" ? "Google Gemini" : "OpenAI"} API key`}</div>
          </div>
        </div>
        <button className="btn btn-ghost btn-icon -mr-2 -mt-1 h-8 w-8" aria-label="Close" onClick={onClose}>
          <CloseIcon size={16} />
        </button>
      </div>

      <ol className="space-y-2.5 text-[14px]">
        <li className="flex items-center gap-3">
          <Num n={1} />
          <span className="flex-1 font-[600]">{page.open}</span>
          <button className="btn btn-soft btn-sm" onClick={() => recordings.openKeys(service)}>
            Open <ExternalIcon size={14} />
          </button>
        </li>
        <li className="flex items-center gap-3">
          <Num n={2} />
          <span className="font-[600]">
            {replacing ? "Create or pick another key" : <>Press <b>{page.create}</b></>}, then copy it
          </span>
        </li>
        <li className="flex items-center gap-3">
          <Num n={3} />
          <span className="font-[600]">Come back here: Hush notices it by itself</span>
        </li>
      </ol>

      <AnimatePresence mode="wait" initial={false}>
        {state.kind === "waiting" && (
          <motion.div key="waiting" {...fade} className="space-y-2">
            <div className="relative flex h-12 items-center gap-2 overflow-hidden rounded-2xl bg-white px-3.5 text-[13px] text-muted" style={{ boxShadow: "inset 0 0 0 1px var(--h-line-2)" }}>
              <span className="absolute inset-0 opacity-60" style={{ background: "linear-gradient(90deg, transparent, rgba(255,224,166,.45), transparent)", backgroundSize: "200% 100%", animation: "h-shimmer 2.4s linear infinite" }} />
              <CopyIcon size={16} className="relative" />
              <span className="relative">Waiting for the copied key…</span>
            </div>
            <div className="flex gap-2">
              <input
                type="password"
                value={manual}
                onChange={(e) => setManual(e.target.value)}
                onPaste={(e) => {
                  const text = e.clipboardData.getData("text");
                  if (text) setTimeout(() => check(text));
                }}
                onKeyDown={(e) => e.key === "Enter" && check(manual)}
                placeholder="…or paste it here"
                spellCheck={false}
                autoComplete="off"
                className="field h-10 min-w-0 flex-1 text-[13px]"
              />
              <button className="btn btn-soft btn-sm h-10" disabled={!manual.trim()} onClick={() => check(manual)}>
                Check
              </button>
            </div>
          </motion.div>
        )}
        {state.kind === "checking" && (
          <motion.div key="checking" {...fade} className="flex h-[92px] items-center gap-3 rounded-2xl bg-white px-4" style={{ boxShadow: "inset 0 0 0 1px var(--h-line)" }}>
            <Spinner />
            <div className="text-[14px] font-semibold">Checking the key with {name}…</div>
          </motion.div>
        )}
        {state.kind === "saved" && (
          <motion.div key="saved" {...fade} className="flex h-[92px] items-center gap-3 rounded-2xl bg-white px-4" style={{ boxShadow: "inset 0 0 0 1px rgba(31,157,114,.35)" }}>
            <span className="grid h-7 w-7 place-items-center rounded-full bg-green text-white">
              <CheckIcon size={15} draw />
            </span>
            <div>
              <div className="text-[14px] font-semibold">{use === "translate" ? "The key works. Live Translate is ready." : "The key works. Transcripts are ready."}</div>
              <div className="text-[12px] text-muted">{use === "translate" ? "Pick your languages and switch it on during a call." : "Open a recording and let Hush write it down."}</div>
            </div>
          </motion.div>
        )}
        {state.kind === "error" && (
          <motion.div key="error" {...fade} className="space-y-2">
            <div className="rounded-2xl bg-[#fdecea] px-3.5 py-3 text-[13px] leading-snug text-red">{state.message}</div>
            <button className="btn btn-soft btn-sm" onClick={() => setState({ kind: "waiting" })}>
              Try another key
            </button>
          </motion.div>
        )}
      </AnimatePresence>

      <div className="space-y-1.5 rounded-2xl bg-white/60 p-3 text-[12px] leading-snug text-muted" style={{ boxShadow: "inset 0 0 0 1px var(--h-line)" }}>
        <p className="flex items-start gap-1.5">
          <LockIcon size={13} className="mt-px shrink-0" />
          The key stays in Hush's settings folder on this computer. {use === "translate" ? "Noise cancellation never leaves your computer; Live Translate sends your voice to Google while it is on." : `Recordings stay here too, until you ask for a transcript: then their speech goes to ${name}.`}
        </p>
        <p className="flex items-start gap-1.5">
          <KeyIcon size={13} className="mt-px shrink-0" />
          {page.cost}
        </p>
      </div>
    </div>
  );
}

const fade = {
  initial: { opacity: 0, y: 8, filter: "blur(4px)" },
  animate: { opacity: 1, y: 0, filter: "blur(0px)" },
  exit: { opacity: 0, y: -6, filter: "blur(4px)" },
  transition: { duration: 0.26 },
};

function Num({ n }: { n: number }) {
  return (
    <span className="grid h-6 w-6 shrink-0 place-items-center rounded-full bg-white text-[12px] font-bold" style={{ boxShadow: "inset 0 0 0 1px var(--h-line-2)" }}>
      {n}
    </span>
  );
}
