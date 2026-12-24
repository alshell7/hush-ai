// Meeting recordings: the recorder's state, the library, transcripts, insights and prompts, on
// top of the backend bridge, with a browser simulation.
import { useSyncExternalStore } from "react";
import type { AppId, Meeting, Side } from "./features";
import { emit, invoke, isTauri, on, simulated, simSettings, type Settings } from "./ipc";
import { getStore, saveSettings } from "./store";

export type Service = "google" | "openAi";
export type RecordAuto = "off" | "meetings" | "calls";

export interface Prompt {
  id: string;
  name: string;
  text: string;
}

export interface Preset extends Prompt {
  note: string;
}

export interface MeetingRule {
  record: boolean | null;
  prompt: string | null;
}

declare module "./ipc" {
  interface Settings {
    /** Which calls Hush records by itself. */
    recordAuto: RecordAuto;
    /** The user knows to tell the others. */
    recordNotice: boolean;
    /** Days until a recording is deleted; 0 keeps them. */
    recordKeepDays: number;
    /** Transcribe each recording and make its insights when it ends. */
    recordProcess: boolean;
    recordService: Service;
    insightStrong: boolean;
    insightPrompt: string;
    prompts: Prompt[];
    meetingRules: Record<string, MeetingRule>;
  }
  interface EventMap {
    recorder: RecorderInfo;
    recordings: Recording[];
    openai: string | null;
    "record-ask": null;
  }
}

export interface RecorderInfo {
  on: boolean;
  /** When it started, in Unix milliseconds. */
  id: number | null;
  title: string | null;
  auto: boolean;
  /** Whose voice was heard so far. */
  me: boolean;
  them: boolean;
  theirsPossible: boolean;
  message: string | null;
}

export interface Recording {
  id: number;
  duration: number | null;
  title: string | null;
  meeting: string | null;
  meetingTitle: string | null;
  app: AppId | null;
  starred: boolean;
  me: boolean;
  them: boolean;
  bytes: number;
  transcribed: boolean;
  insights: number;
  preview: string;
  job: { stage: "transcribing" | "thinking"; progress: number } | null;
  problem: string | null;
}

export interface SpokenLine {
  from: number;
  to: number;
  side: Side;
  text: string;
}

export interface Insight {
  id: number;
  prompt: string;
  name: string;
  model: string;
  text: string;
  tokens: [number, number];
}

export interface RecordingDetail {
  recording: Recording;
  service: Service | null;
  lines: SpokenLine[];
  insights: Insight[];
}

export const recordings = {
  info: () => invoke<RecorderInfo>("recorder_info"),
  start: () => invoke<void>("recording_start"),
  stop: () => invoke<void>("recording_stop"),
  /** From the notch and the tray widget: the main window asks first when it must. */
  toggle: () => invoke<void>("recording_toggle"),
  list: () => invoke<Recording[]>("recordings_list"),
  get: (id: number) => invoke<RecordingDetail>("recording_get", { id }),
  rename: (id: number, title: string) => invoke<void>("recording_rename", { id, title }),
  star: (id: number, starred: boolean) => invoke<void>("recording_star", { id, on: starred }),
  remove: (id: number) => invoke<void>("recording_delete", { id }),
  audio: (id: number) => invoke<string>("recording_audio", { id }),
  transcribe: (id: number) => invoke<void>("recording_transcribe", { id }),
  insight: (id: number, prompt: string | null) => invoke<void>("recording_insight", { id, prompt }),
  removeInsight: (id: number, insight: number) => invoke<void>("recording_insight_delete", { id, insight }),
  export: (id: number, path: string, audio: boolean) => invoke<void>("recording_export", { id, path, audio }),
  presets: () => invoke<Preset[]>("insight_presets"),
  openaiHint: () => invoke<string | null>("openai_hint"),
  openaiSetKey: (key: string) => invoke<void>("openai_set_key", { key }),
  openaiRemoveKey: () => invoke<void>("openai_remove_key"),
  openKeys: (service: Service) => invoke<void>("service_open_keys", { service }),
};

export const SERVICES: Record<Service, { name: string; transcriber: string; quick: string; strong: string; perMinute: number }> = {
  google: { name: "Google", transcriber: "Gemini Transcribe 1", quick: "Gemini 3.5 Flash-Lite", strong: "Gemini 3.8 Flash", perMinute: 0.005 },
  openAi: { name: "OpenAI", transcriber: "GPT Transcribe", quick: "GPT-6 Luna", strong: "GPT-6.2 Sol", perMinute: 0.0045 },
};

/** What a call costs at most: speech is billed, pauses are not sent. */
export function costOf(service: Service, ms: number) {
  const dollars = (SERVICES[service].perMinute * ms) / 60_000;
  return dollars < 0.01 ? "less than 1 cent" : dollars < 1 ? `about ${Math.ceil(dollars * 100)} cents` : `about $${dollars.toFixed(2)}`;
}

/** An OpenAI API key as its page shows it. */
export const OPENAI_KEY_PATTERN = /^sk-[0-9A-Za-z_-]{20,}$/;

// ---------------------------------------------------------------- Names, prompts, meetings

/** A recording's name: the user's, the meeting's, or when it happened. */
export function recordingTitle(r: { title: string | null; meetingTitle: string | null; id: number }) {
  return r.title ?? r.meetingTitle ?? `Call at ${new Date(r.id).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })}`;
}

/** "4:07", "1:02:09". */
export function timecode(ms: number) {
  const s = Math.max(0, Math.floor(ms / 1000));
  const two = (n: number) => String(n).padStart(2, "0");
  return s >= 3600 ? `${Math.floor(s / 3600)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}` : `${Math.floor(s / 60)}:${two(s % 60)}`;
}

/** The name a repeating meeting has every time: its id without the date. */
export const series = (meeting: string) => (meeting.includes("@") ? meeting.slice(0, meeting.lastIndexOf("@")) : meeting);

/** Every prompt: the user's own first. */
export function allPrompts(settings: Settings | null, presets: Preset[]): Preset[] {
  return [...(settings?.prompts ?? []).map((p) => ({ ...p, note: "Your prompt" })), ...presets];
}

/** The prompt a recording gets: its meeting's own, or the default. */
export function promptFor(settings: Settings, meeting: string | null) {
  return (meeting && settings.meetingRules?.[series(meeting)]?.prompt) || settings.insightPrompt || "notes";
}

export function setRule(meeting: string, patch: Partial<MeetingRule>) {
  const rules = { ...(getStore().settings?.meetingRules ?? {}) };
  const rule: MeetingRule = { ...(rules[series(meeting)] ?? { record: null, prompt: null }), ...patch };
  if (rule.record === null && rule.prompt === null) delete rules[series(meeting)];
  else rules[series(meeting)] = rule;
  return saveSettings({ meetingRules: rules });
}

export function savePrompt(prompt: Prompt) {
  const prompts = getStore().settings?.prompts ?? [];
  const known = prompts.some((p) => p.id === prompt.id);
  return saveSettings({ prompts: known ? prompts.map((p) => (p.id === prompt.id ? prompt : p)) : [...prompts, prompt] });
}

export function deletePrompt(id: string) {
  const settings = getStore().settings;
  if (!settings) return;
  const rules = Object.fromEntries(
    Object.entries(settings.meetingRules ?? {})
      .map(([key, rule]) => [key, rule.prompt === id ? { ...rule, prompt: null } : rule] as const)
      .filter(([, rule]) => rule.record !== null || rule.prompt !== null),
  );
  return saveSettings({
    prompts: (settings.prompts ?? []).filter((p) => p.id !== id),
    meetingRules: rules,
    ...(settings.insightPrompt === id ? { insightPrompt: "notes" } : {}),
  });
}

// ---------------------------------------------------------------- Store

interface RecordingState {
  recorder: RecorderInfo;
  /** Newest first; `null` until a view asks. */
  list: Recording[] | null;
  presets: Preset[];
  openaiHint: string | null;
  /** Something waits until the user agreed to tell the others about recordings. */
  ask: (() => void) | null;
}

const OFF: RecorderInfo = { on: false, id: null, title: null, auto: false, me: false, them: false, theirsPossible: true, message: null };
let state: RecordingState = { recorder: OFF, list: null, presets: [], openaiHint: null, ask: null };
const subscribers = new Set<() => void>();

export function setRecordings(patch: Partial<RecordingState>) {
  state = { ...state, ...patch };
  subscribers.forEach((fn) => fn());
}

export function useRecordings<T>(select: (s: RecordingState) => T): T {
  return useSyncExternalStore(
    (fn) => {
      subscribers.add(fn);
      return () => subscribers.delete(fn);
    },
    () => select(state),
  );
}

/** Do something that records people, after the user agreed once to tell them. */
export function withNotice(action: () => void) {
  if (getStore().settings?.recordNotice) action();
  else setRecordings({ ask: action });
}

let started = false;
export async function startRecordings(overlay: boolean) {
  if (started) return;
  started = true;
  await on("recorder", (recorder) => setRecordings({ recorder }));
  recordings.info().then((recorder) => setRecordings({ recorder }), () => undefined);
  if (overlay) return;
  await on("recordings", (list) => setRecordings({ list }));
  await on("openai", (openaiHint) => setRecordings({ openaiHint }));
  await on("record-ask", () => withNotice(() => recordings.start()));
  recordings.presets().then((presets) => setRecordings({ presets }), () => undefined);
  recordings.openaiHint().then((openaiHint) => setRecordings({ openaiHint }), () => undefined);
}

export async function loadRecordings() {
  if (state.list) return;
  const list = await recordings.list().catch(() => []);
  setRecordings({ list });
}

// ---------------------------------------------------------------- Simulation

if (!isTauri) {
  const params = new URLSearchParams(typeof location === "undefined" ? "" : location.search);
  const minute = 60_000;
  const hours = (n: number) => Date.now() - n * 60 * minute;
  const base = { title: null, starred: false, me: true, them: true, job: null, problem: null };
  const lines: SpokenLine[] = [
    { side: "me", from: 3_000, to: 8_500, text: "Hi Priya, thanks for making time. Did you get a chance to look at the proposal?" },
    { side: "them", from: 10_100, to: 16_400, text: "I did. We like the noise cancellation part, but honestly the price feels high for a team of 40." },
    { side: "me", from: 17_900, to: 21_600, text: "I understand. What budget did you have in mind?" },
    { side: "them", from: 23_100, to: 29_400, text: "Around $18,000 a year. And I would need sign-off from Marcus, our finance lead." },
    { side: "me", from: 30_900, to: 37_000, text: "We could do $19,500 if you commit to two years. I can send a revised quote by Tuesday." },
    { side: "them", from: 44_300, to: 52_800, text: "Hmm, maybe. Two years is a long time for us. Let me talk to Marcus on Monday. Can you also share the security report?" },
    { side: "me", from: 54_300, to: 59_700, text: "Of course. I will send the security report today, and the quote on Tuesday." },
    { side: "them", from: 61_300, to: 65_800, text: "Great. If the report looks fine, we could start with a pilot in February." },
  ];
  const notes = `## Summary
Priya likes the product but finds the price high for 40 people. A February pilot is likely if the security report holds up and Marcus signs off.

## Next steps
- [ ] Me: send the security report (today)
- [ ] Me: send a revised quote (Tuesday)
- [ ] Priya: talk to Marcus about the budget (Monday)

## Open questions
- **Two years** is a maybe, not a yes: "a long time for us"
- $19,500 offered against a budget of about $18,000`;
  const presets: Preset[] = [
    ["notes", "Meeting notes", "Summary, decisions, next steps", "Write meeting notes.\n## Summary: at most 3 sentences, the outcome first.\n## Decisions: only what both sides agreed on, and why.\n## Next steps: `- [ ] who: what (when)`.\n## Open questions: what stayed unresolved, and doubts or conditions people voiced."],
    ["actions", "Action items", "Who does what, by when", "List every commitment, explicit or implied, mine first."],
    ["email", "Follow-up email", "Ready to send", "Write the follow-up email I send to them after this call."],
    ["sales", "Sales call", "Needs, objections, chance to close", "Analyse this sales call for me."],
    ["interview", "Interview", "Evidence for and against", "Assess this job interview from evidence only."],
    ["one-on-one", "1:1", "Mood, blockers, promises", "Summarise this one-on-one."],
    ["feedback", "Customer feedback", "Problems and wishes, with quotes", "Extract product feedback from this customer call."],
    ["between-the-lines", "Between the lines", "What was meant but not said", "Read between the lines of this call."],
  ].map(([id, name, note, text]) => ({ id, name, note, text }));
  let list: Recording[] =
    params.get("recordings") === "0"
      ? []
      : [
          { ...base, id: hours(2), duration: 32 * minute, meeting: "3@1", meetingTitle: "Customer call · Northwind", app: "teams", bytes: 8.1e6, transcribed: true, insights: 1, starred: true, preview: "Priya likes the product but finds the price high for 40 people." },
          { ...base, id: hours(5), duration: 14 * minute, meeting: "2@1", meetingTitle: "Team standup", app: "meet", bytes: 3.4e6, transcribed: false, insights: 0, preview: "" },
          { ...base, id: hours(27), duration: 51 * minute, meeting: null, meetingTitle: null, app: null, bytes: 12.6e6, transcribed: true, insights: 0, preview: "So the first thing is the launch date, we said the ninth" },
        ];
  const insights: Record<number, Insight[]> = list[0] ? { [list[0].id]: [{ id: 1, prompt: "notes", name: "Meeting notes", model: "gemini-3.5-flash-lite", text: notes, tokens: [467, 209] }] } : {};
  let recorder: RecorderInfo = params.get("recording") === "1" ? { ...OFF, on: true, id: Date.now() - 754_000, title: "Design review", me: true, them: true } : OFF;
  let hint: string | null = null;
  const show = () => emit("recordings", (list = [...list]));
  const update = (id: unknown, patch: Partial<Recording>) => {
    list = list.map((r) => (r.id === id ? { ...r, ...patch } : r));
    show();
  };
  const setRecorder = (next: RecorderInfo) => emit("recorder", (recorder = next));
  const start = () => {
    setRecorder({ ...OFF, on: true, id: Date.now(), title: null });
    setTimeout(() => recorder.on && setRecorder({ ...recorder, me: true }), 1500);
    setTimeout(() => recorder.on && setRecorder({ ...recorder, them: true }), 3000);
  };
  const stop = () => {
    if (!recorder.id) return;
    const id = recorder.id;
    list = [{ ...base, id, duration: Date.now() - id, meeting: null, meetingTitle: recorder.title, app: null, bytes: 2e5, transcribed: false, insights: 0, preview: "" }, ...list];
    setRecorder(OFF);
    show();
  };
  const work = (id: number, prompt: string | null) => {
    const known = list.find((r) => r.id === id)?.transcribed;
    const think = () => {
      const chosen = allPrompts(simSettings(), presets).find((p) => p.id === prompt);
      if (!prompt) return update(id, { job: null, transcribed: true });
      update(id, { transcribed: true, job: { stage: "thinking", progress: 0 } });
      setTimeout(() => {
        insights[id] = [{ id: Date.now(), prompt, name: chosen?.name ?? "Meeting notes", model: "gemini-3.5-flash-lite", text: notes, tokens: [467, 209] }, ...(insights[id] ?? []).filter((i) => i.prompt !== prompt)];
        update(id, { job: null, insights: insights[id].length, preview: "Priya likes the product but finds the price high for 40 people." });
      }, 1400);
    };
    if (known && prompt) return think();
    let progress = 0;
    const timer = setInterval(() => {
      progress += 0.12;
      if (progress >= 1) {
        clearInterval(timer);
        think();
      } else update(id, { job: { stage: "transcribing", progress } });
    }, 160);
  };
  Object.assign(simulated, {
    recorder_info: () => recorder,
    recording_start: start,
    recording_stop: stop,
    recording_toggle: () => (recorder.on ? stop() : start()),
    recordings_list: () => list,
    recording_get: ({ id }: Record<string, unknown>) => {
      const recording = list.find((r) => r.id === id);
      if (!recording) throw new Error("This recording was deleted.");
      return { recording, service: recording.transcribed ? "google" : null, lines: recording.transcribed ? lines : [], insights: insights[recording.id] ?? [] };
    },
    recording_rename: ({ id, title }: Record<string, unknown>) => update(id, { title: String(title).trim() || null }),
    recording_star: ({ id, on }: Record<string, unknown>) => update(id, { starred: !!on }),
    recording_delete: ({ id }: Record<string, unknown>) => {
      list = list.filter((r) => r.id !== id);
      show();
    },
    recording_audio: () => "../samples/hush.mp3",
    recording_transcribe: ({ id }: Record<string, unknown>) => work(Number(id), null),
    recording_insight: ({ id, prompt }: Record<string, unknown>) => work(Number(id), (prompt as string) ?? "notes"),
    recording_insight_delete: ({ id, insight }: Record<string, unknown>) => {
      insights[Number(id)] = (insights[Number(id)] ?? []).filter((i) => i.id !== insight);
      update(id, { insights: insights[Number(id)].length });
    },
    recording_export: () => undefined,
    insight_presets: () => presets,
    openai_hint: () => hint,
    openai_set_key: ({ key }: Record<string, unknown>) =>
      new Promise<void>((resolve) =>
        setTimeout(() => {
          emit("openai", (hint = String(key).slice(-4)));
          resolve();
        }, 700),
      ),
    openai_remove_key: () => emit("openai", (hint = null)),
    service_open_keys: () => undefined,
  });
}

export type { Meeting };
