// Recorded meetings: the list on the left; on the right one recording with its player, its
// insights and its transcript.
import { AnimatePresence, motion } from "motion/react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { AppIcon } from "../components/AppIcons";
import { Picker, Segmented, Spinner, Toggle } from "../components/Controls";
import { KeyConnect } from "../components/GeminiKeyConnect";
import { ArrowRightIcon, CopyIcon, DownloadIcon, LockIcon, NotesIcon, PauseIcon, PencilIcon, PlayIcon, RefreshIcon, SearchIcon, SlidersIcon, SparkleIcon, StarIcon, TrashIcon, WaveIcon } from "../components/Icons";
import { Markdown } from "../components/Markdown";
import { Mochi } from "../components/Mochi";
import { Modal } from "../components/Modal";
import { PromptLibrary, PromptPicker, usePrompts } from "../components/Prompts";
import { RecordButton, RecordDot, RecordHeard, RecordTime } from "../components/Record";
import { RecordingOptions, useServiceKey } from "../components/RecordingOptions";
import { toast } from "../components/Toast";
import { mediaUrl } from "../lib/features";
import { formatBytes, isTauri } from "../lib/ipc";
import { costOf, loadRecordings, promptFor, recordings, recordingTitle, SERVICES, series, setRule, timecode, useRecordings, type Insight, type Recording, type RecordingDetail, type SpokenLine } from "../lib/recordings";
import { useApp } from "../lib/store";
import { clockTime, pastDay, useNow } from "../lib/time";

export function Recordings() {
  const list = useRecordings((s) => s.list);
  const [selected, setSelected] = useState<number | null>(null);
  const [options, setOptions] = useState(false);
  useEffect(() => {
    loadRecordings();
  }, []);
  // The newest one, until the user opens another; also after deleting the open one.
  const current = list?.find((r) => r.id === selected) ?? list?.[0] ?? null;

  return (
    <main className="grid min-h-0 flex-1 grid-cols-[minmax(240px,290px)_1fr] gap-4">
      <Library list={list} selected={current?.id ?? null} onSelect={setSelected} onOptions={() => setOptions(true)} />
      <section className="glass flex min-h-0 flex-col overflow-hidden">{current ? <Detail key={current.id} recording={current} /> : list ? <Empty onOptions={() => setOptions(true)} /> : null}</section>
      <AnimatePresence>
        {options && (
          <Modal title="Meeting recordings" onClose={() => setOptions(false)}>
            <div className="scroll -mx-2 max-h-[64vh] divide-y divide-[var(--h-line)] px-2">
              <RecordingOptions />
            </div>
          </Modal>
        )}
      </AnimatePresence>
    </main>
  );
}

function Library({ list, selected, onSelect, onOptions }: { list: Recording[] | null; selected: number | null; onSelect: (id: number) => void; onOptions: () => void }) {
  const [query, setQuery] = useState("");
  const [starred, setStarred] = useState(false);
  const recorder = useRecordings((s) => s.recorder);
  const now = useNow(60_000);
  const groups = useMemo(() => {
    const q = query.trim().toLowerCase();
    const map = new Map<string, Recording[]>();
    for (const r of list ?? []) {
      if ((starred && !r.starred) || (q && !`${recordingTitle(r)} ${r.preview}`.toLowerCase().includes(q))) continue;
      const day = pastDay(r.id, now);
      map.set(day, [...(map.get(day) ?? []), r]);
    }
    return [...map.entries()];
  }, [list, query, starred, now]);
  const size = (list ?? []).reduce((sum, r) => sum + r.bytes, 0);

  return (
    <section className="glass flex min-h-0 flex-col p-4">
      <div className="mb-2.5 flex items-center justify-between gap-2 pl-1">
        <div>
          <div className="text-[15px] font-semibold">Recordings</div>
          <div className="text-[11px] text-muted">{list?.length ? `${list.length} · ${formatBytes(size)} on this computer` : "Kept on this computer"}</div>
        </div>
        <button className="btn btn-ghost btn-icon h-8 w-8" title="Recording options" aria-label="Recording options" onClick={onOptions}>
          <SlidersIcon size={17} />
        </button>
      </div>
      {!!list?.length && (
        <div className="mb-2 flex gap-1.5">
          <label className="field flex h-9 min-w-0 flex-1 items-center gap-2">
            <SearchIcon size={14} className="shrink-0 text-faint" />
            <input value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search recordings" className="min-w-0 flex-1 bg-transparent text-[13px] outline-none placeholder:text-faint" />
          </label>
          <button className={`btn btn-icon h-9 w-9 shrink-0 rounded-xl ${starred ? "bg-[#fff3d9] text-amber" : "btn-ghost text-muted"}`} aria-pressed={starred} aria-label="Only starred" title="Only starred" onClick={() => setStarred(!starred)}>
            <StarIcon size={15} filled={starred} />
          </button>
        </div>
      )}
      <AnimatePresence initial={false}>
        {recorder.on && (
          <motion.div initial={{ opacity: 0, height: 0 }} animate={{ opacity: 1, height: "auto" }} exit={{ opacity: 0, height: 0 }} className="shrink-0 overflow-hidden">
            <div className="mb-2 rounded-2xl bg-[#fff6f5] px-3 py-2.5" style={{ boxShadow: "inset 0 0 0 1px rgba(229,72,77,.16)" }}>
              <div className="flex items-center gap-2 text-[13px] font-[620]">
                <RecordDot /> <span className="min-w-0 flex-1 truncate">{recorder.title ?? "Recording now"}</span> <RecordTime className="text-[#b3353a]" />
              </div>
              <div className="mt-1 text-[12px]">
                <RecordHeard />
              </div>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
      <div className="scroll -mx-2 min-h-0 flex-1 space-y-3 px-2">
        {groups.map(([day, items]) => (
          <div key={day}>
            <div className="eyebrow mb-1 px-1.5">{day}</div>
            <ul className="space-y-1">
              {items.map((r) => (
                <li key={r.id}>
                  <button onClick={() => onSelect(r.id)} aria-current={selected === r.id} className="row-item flex w-full items-start gap-2.5 px-2.5 py-2 text-left">
                    <span className="icon-tile mt-0.5 h-7 w-7 rounded-lg">
                      {r.app ? <AppIcon app={r.app} size={15} /> : <WaveIcon size={14} className="text-ink-2" />}
                    </span>
                    <span className="min-w-0 flex-1">
                      <span className="flex items-center gap-1">
                        <span className="truncate text-[13px] font-[620]">{recordingTitle(r)}</span>
                        {r.starred && <StarIcon filled size={11} className="shrink-0 text-amber" />}
                      </span>
                      {r.preview && <span className="block truncate text-[12px] leading-snug text-muted">{r.preview}</span>}
                      <span className="mt-0.5 flex items-center gap-1.5 text-[11px] text-muted">
                        <span className="tabular-nums">{clockTime(r.id)}</span>·<span className="tabular-nums">{timecode(r.duration ?? 0)}</span>
                        {r.job ? <Spinner size={9} /> : r.insights > 0 ? <span className="text-green">· Notes</span> : r.transcribed ? <span>· Transcript</span> : null}
                      </span>
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </div>
        ))}
        {!!list?.length && groups.length === 0 && <div className="py-6 text-center text-[12px] text-muted">Nothing matches.</div>}
        {list?.length === 0 && !recorder.on && (
          <div className="flex flex-col items-center gap-3 px-3 py-10 text-center">
            <Mochi size={52} mood="sleep" />
            <div className="text-[12px] leading-snug text-muted">Nothing recorded yet.</div>
          </div>
        )}
      </div>
    </section>
  );
}

function Empty({ onOptions }: { onOptions: () => void }) {
  const point = (icon: ReactNode, title: string, text: string) => (
    <li className="flex items-start gap-3 text-left">
      <span className="icon-tile h-8 w-8 rounded-lg">
        {icon}
      </span>
      <span>
        <span className="block text-[13px] font-[620]">{title}</span>
        <span className="block text-[13px] leading-snug text-muted">{text}</span>
      </span>
    </li>
  );
  return (
    <div className="grid flex-1 place-items-center p-8">
      <div className="flex max-w-[380px] flex-col items-center gap-5 text-center">
        <Mochi size={64} mood="happy" />
        <div>
          <h2 className="text-[20px] font-[650] tracking-[-0.025em]">Be in the meeting, not in your notes</h2>
          <p className="mt-1.5 text-[13px] leading-snug text-muted">Record your voice and theirs, and read what mattered a moment after you hang up.</p>
        </div>
        <ul className="w-full space-y-3">
          {point(<WaveIcon size={16} />, "Both sides, cleaned", "About 15 MB for an hour, in any meeting app.")}
          {point(<SparkleIcon size={16} />, "Notes your way", "Decisions, action items, a follow-up email, or your own prompt.")}
          {point(<LockIcon size={16} />, "Yours", "Files stay on this computer. Speech leaves it only when you ask for a transcript.")}
        </ul>
        <div className="flex gap-2">
          <RecordButton />
          <button className="btn btn-ghost" onClick={onOptions}>
            Options
          </button>
        </div>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- One recording

function useDetail(recording: Recording) {
  const [detail, setDetail] = useState<RecordingDetail | null>(null);
  const { id, transcribed, insights, job, preview } = recording;
  const busy = !!job;
  useEffect(() => {
    let current = true;
    recordings.get(id).then(
      (d) => current && setDetail(d),
      (e) => toast(String(e), "error"),
    );
    return () => {
      current = false;
    };
  }, [id, transcribed, insights, busy, preview]);
  return detail;
}

function Detail({ recording }: { recording: Recording }) {
  const detail = useDetail(recording);
  const [tab, setTab] = useState<"insights" | "transcript">("insights");
  const player = usePlayer(recording.id);
  const lines = detail?.lines ?? [];
  return (
    <>
      <Header recording={recording} />
      <PlayerBar player={player} recording={recording} lines={lines} />
      <div className="flex items-center justify-between gap-3 px-5 pt-3.5">
        <div className="w-[220px]">
          <Segmented size="sm" label="Show" value={tab} options={[{ value: "insights", label: "Insights" }, { value: "transcript", label: "Transcript" }]} onChange={setTab} />
        </div>
        {recording.transcribed && tab === "transcript" && (
          <span className="flex items-center gap-1">
            <CopyButton text={() => lines.map((l) => `[${timecode(l.from)}] ${l.side === "me" ? "Me" : "Them"}: ${l.text}`).join("\n")} label="Copy transcript" />
            <button className="btn btn-ghost btn-icon h-8 w-8" title="Transcribe again" aria-label="Transcribe again" disabled={!!recording.job} onClick={() => recordings.transcribe(recording.id)}>
              <RefreshIcon size={15} />
            </button>
          </span>
        )}
        {recording.transcribed && tab === "insights" && <NewInsight recording={recording} made={detail?.insights ?? []} />}
      </div>
      <div className="scroll min-h-0 flex-1 px-5 pt-3.5">
        <Problem recording={recording} />
        {!recording.transcribed ? <MakeNotes recording={recording} /> : tab === "insights" ? <Insights recording={recording} insights={detail?.insights ?? null} /> : <Lines lines={lines} player={player} />}
      </div>
    </>
  );
}

function Header({ recording }: { recording: Recording }) {
  const [renaming, setRenaming] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const title = recordingTitle(recording);
  const day = new Date(recording.id).toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" });
  return (
    <div className="flex items-center gap-3 px-5 pb-3 pt-4">
      <div className="min-w-0 flex-1">
        {renaming ? (
          <input
            autoFocus
            aria-label="Name"
            defaultValue={title}
            onFocus={(e) => e.target.select()}
            onBlur={(e) => {
              setRenaming(false);
              if (e.target.value.trim() !== title) recordings.rename(recording.id, e.target.value).catch((x) => toast(String(x), "error"));
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") e.currentTarget.blur();
              if (e.key === "Escape") {
                e.currentTarget.value = title;
                e.currentTarget.blur();
              }
            }}
            className="field -ml-3 h-8 w-full max-w-[380px] text-[16px] font-[650] tracking-[-0.02em]"
          />
        ) : (
          <button className="group flex max-w-full cursor-text items-center gap-1.5 text-left" title="Rename" onClick={() => setRenaming(true)}>
            <span className="truncate text-[17px] font-[650] leading-8 tracking-[-0.02em]">{title}</span>
            <PencilIcon size={13} className="shrink-0 text-faint opacity-0 transition-opacity group-hover:opacity-100" />
          </button>
        )}
        <div className="text-[12px] text-muted">
          {day}, {clockTime(recording.id)} · {timecode(recording.duration ?? 0)} · {formatBytes(recording.bytes)}
          {recording.me !== recording.them && <span className="text-amber"> · Only {recording.me ? "your" : "their"} voice</span>}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-0.5">
        <button className={`btn btn-ghost btn-icon h-8 w-8 ${recording.starred ? "text-amber" : ""}`} aria-pressed={recording.starred} aria-label="Star" title={recording.starred ? "Starred: never deleted by itself" : "Star"} onClick={() => recordings.star(recording.id, !recording.starred)}>
          <StarIcon size={16} filled={recording.starred} />
        </button>
        <button className="btn btn-ghost btn-icon h-8 w-8" aria-label="Save as a file" title="Save as a file" onClick={() => save(recording)}>
          <DownloadIcon size={16} />
        </button>
        {deleting ? (
          <button autoFocus className="btn btn-sm h-8 bg-[#fdecea] px-3 text-[13px] text-red" onBlur={() => setDeleting(false)} onClick={() => recordings.remove(recording.id).then(() => toast("Recording deleted."), (e) => toast(String(e), "error"))}>
            Delete for good
          </button>
        ) : (
          <button className="btn btn-ghost btn-icon h-8 w-8 hover:text-red" aria-label="Delete" title="Delete" disabled={!!recording.job} onClick={() => setDeleting(true)}>
            <TrashIcon size={16} />
          </button>
        )}
      </div>
    </div>
  );
}

async function save(recording: Recording) {
  try {
    if (!isTauri) return toast("Saved (preview).");
    const { save } = await import("@tauri-apps/plugin-dialog");
    const notes = { name: "Notes and transcript", extensions: ["md"] };
    const audio = { name: "Audio", extensions: ["ogg"] };
    const name = recordingTitle(recording).replace(/[\\/:*?"<>|]/g, "-");
    const path = await save({ defaultPath: `${name}.${recording.transcribed ? "md" : "ogg"}`, filters: recording.transcribed ? [notes, audio] : [audio] });
    if (!path) return;
    await recordings.export(recording.id, path, /\.ogg$/i.test(path));
    toast("Saved.");
  } catch (e) {
    toast(String(e), "error");
  }
}

function Problem({ recording }: { recording: Recording }) {
  if (!recording.problem || recording.job) return null;
  return <div className="mb-3 rounded-2xl bg-[#fdecea] px-3.5 py-2.5 text-[13px] leading-snug text-red">{recording.problem}</div>;
}

function Working({ recording }: { recording: Recording }) {
  const job = recording.job!;
  const writing = job.stage === "transcribing";
  return (
    <div className="flex items-center gap-3.5 rounded-2xl bg-white/85 p-4" style={{ boxShadow: "inset 0 0 0 1px var(--h-line)" }}>
      <Mochi size={42} mood="happy" />
      <div className="min-w-0 flex-1">
        <div className="text-[14px] font-[620]">{writing ? "Writing down who said what…" : "Finding what mattered…"}</div>
        <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-[rgba(30,27,24,.07)]">
          {writing ? (
            <motion.div className="h-full rounded-full" style={{ background: "var(--h-opal-strong)" }} initial={false} animate={{ width: `${Math.max(6, job.progress * 100)}%` }} transition={{ ease: "easeOut", duration: 0.5 }} />
          ) : (
            <div className="h-full w-full rounded-full" style={{ background: "linear-gradient(90deg, #ffe0a6, #9fe8b8, #ffe0a6)", backgroundSize: "200% 100%", animation: "h-shimmer 1.6s linear infinite" }} />
          )}
        </div>
      </div>
    </div>
  );
}

/** Before the transcript: what to make, where it goes and what it costs. */
function MakeNotes({ recording }: { recording: Recording }) {
  const settings = useApp((s) => s.settings)!;
  const service = settings.recordService ?? "google";
  const key = useServiceKey(service);
  const [prompt, setPrompt] = useState(() => promptFor(settings, recording.meeting));
  const [connect, setConnect] = useState(false);
  const name = SERVICES[service].name;
  if (recording.job) return <Working recording={recording} />;
  return (
    <div className="mx-auto flex max-w-[400px] flex-col items-center gap-4 py-7 text-center">
      <span className="grid h-14 w-14 place-items-center rounded-2xl" style={{ background: "var(--h-opal)" }}>
        <NotesIcon size={26} />
      </span>
      <div>
        <h3 className="text-[17px] font-[650] tracking-[-0.02em]">Turn this call into notes</h3>
        <p className="mt-1 text-[13px] leading-snug text-muted">
          Its speech goes to {name} with your key. It costs {costOf(service, recording.duration ?? 0)}.
        </p>
      </div>
      <div className="w-full max-w-[260px]">
        <PromptPicker label="Prompt" value={prompt} onChange={(id) => id && setPrompt(id)} />
      </div>
      <div className="flex gap-2">
        {key ? (
          <>
            <button className="btn btn-primary" onClick={() => recordings.insight(recording.id, prompt)}>
              <SparkleIcon size={16} /> Make notes
            </button>
            <button className="btn btn-ghost" onClick={() => recordings.transcribe(recording.id)}>
              Only the transcript
            </button>
          </>
        ) : (
          <button className="btn btn-primary" onClick={() => setConnect(true)}>
            Add your {name} key <ArrowRightIcon size={15} />
          </button>
        )}
      </div>
      <KeyConnect service={service} use="recordings" open={connect} onClose={() => setConnect(false)} />
    </div>
  );
}

function NewInsight({ recording, made }: { recording: Recording; made: Insight[] }) {
  const prompts = usePrompts();
  const [library, setLibrary] = useState(false);
  const free = prompts.filter((p) => !made.some((i) => i.prompt === p.id));
  return (
    <div className="flex items-center gap-1">
      <div className="w-[178px]">
        <Picker label="Make another insight" icon={<SparkleIcon size={14} />} placeholder="New insight" items={free.map((p) => ({ id: p.id, label: p.name, note: p.note }))} value="" onChange={(id) => id && !recording.job && recordings.insight(recording.id, id)} />
      </div>
      <button className="btn btn-ghost btn-icon h-8 w-8" title="Your prompts" aria-label="Your prompts" onClick={() => setLibrary(true)}>
        <PencilIcon size={14} />
      </button>
      <AnimatePresence>{library && <PromptLibrary onClose={() => setLibrary(false)} />}</AnimatePresence>
    </div>
  );
}

function Insights({ recording, insights }: { recording: Recording; insights: Insight[] | null }) {
  if (!insights) return null;
  return (
    <div className="space-y-3">
      {recording.job && <Working recording={recording} />}
      {insights.map((insight) => (
        <motion.article key={insight.id} layout="position" initial={{ opacity: 0, y: 8 }} animate={{ opacity: 1, y: 0 }} className="group rounded-2xl bg-white/85 p-4" style={{ boxShadow: "inset 0 0 0 1px var(--h-line)" }}>
          <div className="mb-2 flex items-center gap-2">
            <SparkleIcon size={15} className="text-amber" />
            <h3 className="min-w-0 flex-1 truncate text-[14px] font-[650] tracking-[-0.01em]">{insight.name}</h3>
            <span className="flex items-center opacity-60 transition-opacity focus-within:opacity-100 group-hover:opacity-100">
              <CopyButton text={() => insight.text} label="Copy" />
              <button className="btn btn-ghost btn-icon h-8 w-8" title="Make it again" aria-label={`Make ${insight.name} again`} disabled={!!recording.job} onClick={() => recordings.insight(recording.id, insight.prompt)}>
                <RefreshIcon size={14} />
              </button>
              <button className="btn btn-ghost btn-icon h-8 w-8 hover:text-red" title="Delete" aria-label={`Delete ${insight.name}`} onClick={() => recordings.removeInsight(recording.id, insight.id)}>
                <TrashIcon size={14} />
              </button>
            </span>
          </div>
          <Markdown text={insight.text} />
        </motion.article>
      ))}
      {!insights.length && !recording.job && (
        <div className="py-8 text-center text-[13px] text-muted">The transcript is ready. Pick an insight above to get the parts that matter.</div>
      )}
      {recording.meeting && insights.length > 0 && <ForThisMeeting recording={recording} insight={insights[0]} />}
    </div>
  );
}

/** Keep the prompt for the next time this meeting happens. */
function ForThisMeeting({ recording, insight }: { recording: Recording; insight: Insight }) {
  const settings = useApp((s) => s.settings)!;
  const meeting = recording.meeting!;
  const own = settings.meetingRules?.[series(meeting)]?.prompt ?? null;
  const known = usePrompts().some((p) => p.id === insight.prompt);
  if (!known || (!own && insight.prompt === (settings.insightPrompt ?? "notes"))) return null;
  return (
    <div className="flex items-center justify-between gap-3 rounded-2xl px-1 pb-2 text-[13px] text-ink-2">
      <span className="min-w-0">
        Always use <b className="font-[620]">{insight.name}</b> for “{recording.meetingTitle}”
      </span>
      <Toggle label="Always use this prompt for this meeting" on={own === insight.prompt} onChange={(on) => setRule(meeting, { prompt: on ? insight.prompt : null })} />
    </div>
  );
}

function CopyButton({ text, label }: { text: () => string; label: string }) {
  return (
    <button
      className="btn btn-ghost btn-icon h-8 w-8"
      title={label}
      aria-label={label}
      onClick={() =>
        navigator.clipboard.writeText(text()).then(
          () => toast("Copied."),
          () => toast("Could not copy.", "error"),
        )
      }
    >
      <CopyIcon size={14} />
    </button>
  );
}

function Lines({ lines, player }: { lines: SpokenLine[]; player: Player }) {
  const at = player.time * 1000;
  const current = player.started ? lines.findLastIndex((l) => l.from <= at + 150) : -1;
  return (
    <ol className="space-y-0.5 pb-3">
      {lines.map((line, i) => {
        const same = i > 0 && lines[i - 1].side === line.side;
        return (
          <li key={i}>
            <button onClick={() => player.seek(line.from / 1000, true)} className={`grid w-full cursor-pointer grid-cols-[42px_44px_1fr] items-baseline gap-1 rounded-xl px-2 py-1.5 text-left transition-colors hover:bg-white/80 ${i === current ? "bg-white" : ""}`}>
              <span className="text-[11px] tabular-nums text-muted">{timecode(line.from)}</span>
              <span className={`text-[12px] font-[640] ${line.side === "me" ? "text-coral" : "text-teal"}`}>{same ? "" : line.side === "me" ? "You" : "Them"}</span>
              <span className="text-[14px] leading-[1.5] text-ink-2">{line.text}</span>
            </button>
          </li>
        );
      })}
    </ol>
  );
}

// ---------------------------------------------------------------- Player

interface Player {
  playing: boolean;
  /** It played, so the transcript follows it. */
  started: boolean;
  time: number;
  speed: number;
  toggle: () => void;
  seek: (seconds: number, play?: boolean) => void;
  faster: () => void;
}

const SPEEDS = [1, 1.25, 1.5, 2];

/** You are on the left channel and they on the right; both ears hear both. */
function toBothEars(audio: HTMLAudioElement) {
  const context = new AudioContext();
  const mono = new GainNode(context, { channelCount: 1, channelCountMode: "explicit", channelInterpretation: "speakers", gain: 1.7 });
  context.createMediaElementSource(audio).connect(mono).connect(context.destination);
  return context;
}

function usePlayer(id: number): Player {
  const audio = useRef<HTMLAudioElement | null>(null);
  const context = useRef<AudioContext | null>(null);
  const [state, setState] = useState({ playing: false, started: false, time: 0, speed: 1 });
  const patch = (p: Partial<typeof state>) => setState((s) => ({ ...s, ...p }));

  useEffect(
    () => () => {
      audio.current?.pause();
      audio.current = null;
      context.current?.close();
      context.current = null;
    },
    [id],
  );

  const open = async () => {
    if (audio.current) return audio.current;
    const element = new Audio();
    element.crossOrigin = "anonymous";
    element.preload = "auto";
    element.src = await mediaUrl(await recordings.audio(id));
    element.ontimeupdate = () => patch({ time: element.currentTime });
    element.onplay = () => patch({ playing: true, started: true });
    element.onpause = () => patch({ playing: false });
    element.onerror = () => toast("This recording cannot be played here. Save it as a file and open it in another player.", "error");
    context.current = toBothEars(element);
    audio.current = element;
    return element;
  };
  const play = async (element: HTMLAudioElement) => {
    await context.current?.resume();
    element.playbackRate = state.speed;
    await element.play().catch(() => undefined);
  };
  return {
    ...state,
    toggle: () => open().then((a) => (a.paused ? play(a) : a.pause()), (e) => toast(String(e), "error")),
    seek: (seconds, start) =>
      open().then(
        (a) => {
          a.currentTime = seconds;
          patch({ time: seconds });
          if (start) play(a);
        },
        (e) => toast(String(e), "error"),
      ),
    faster: () => {
      const speed = SPEEDS[(SPEEDS.indexOf(state.speed) + 1) % SPEEDS.length];
      if (audio.current) audio.current.playbackRate = speed;
      patch({ speed });
    },
  };
}

function PlayerBar({ player, recording, lines }: { player: Player; recording: Recording; lines: SpokenLine[] }) {
  const length = Math.max(1, (recording.duration ?? 0) / 1000);
  return (
    <div className="mx-5 flex items-center gap-3 rounded-full bg-white/85 py-1.5 pl-1.5 pr-3" style={{ boxShadow: "inset 0 0 0 1px var(--h-line)" }}>
      <button className="btn btn-primary btn-icon h-9 w-9 shrink-0" aria-label={player.playing ? "Pause" : "Play"} onClick={player.toggle}>
        {player.playing ? <PauseIcon size={15} /> : <PlayIcon size={15} />}
      </button>
      <span className="w-10 shrink-0 text-right text-[12px] tabular-nums text-ink-2">{timecode(player.time * 1000)}</span>
      <div className="relative h-7 min-w-0 flex-1">
        {/* Who speaks when: you above the line, they below. */}
        <div className="pointer-events-none absolute inset-0" aria-hidden>
          <div className="absolute inset-x-0 top-1/2 h-px bg-[var(--h-line-2)]" />
          {lines.map((l, i) => (
            <span
              key={i}
              className="absolute rounded-full"
              style={{
                left: `${(l.from / 10 / length).toFixed(3)}%`,
                width: `max(3px, ${((l.to - l.from) / 10 / length).toFixed(3)}%)`,
                height: 5,
                top: l.side === "me" ? 5 : 18,
                background: l.side === "me" ? "var(--h-coral)" : "var(--h-teal)",
                opacity: l.from / 1000 <= player.time ? 0.9 : 0.32,
              }}
            />
          ))}
          <span className="absolute top-0 h-full w-[2px] -translate-x-1/2 rounded-full bg-[var(--h-ink)]" style={{ left: `${Math.min(100, (player.time / length) * 100)}%` }} />
        </div>
        <input type="range" aria-label="Position" min={0} max={length} step={0.1} value={player.time} onChange={(e) => player.seek(Number(e.target.value))} className="absolute inset-0 h-full w-full cursor-pointer opacity-0" />
      </div>
      <span className="shrink-0 text-[12px] tabular-nums text-muted">{timecode(length * 1000)}</span>
      <button className="w-10 shrink-0 cursor-pointer rounded-full py-1 text-[12px] font-[620] text-ink-2 transition-colors hover:bg-[rgba(30,27,24,.05)]" aria-label={`Speed ${player.speed} times`} title="Speed" onClick={player.faster}>
        {player.speed}×
      </button>
    </div>
  );
}
