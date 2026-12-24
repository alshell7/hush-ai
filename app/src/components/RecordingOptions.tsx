// How Hush records meetings and what happens with the recordings. Shown in Settings and from
// the recordings list.
import { AnimatePresence } from "motion/react";
import { useState, type ReactNode } from "react";
import { useFeatures } from "../lib/features";
import { recordings, SERVICES, useRecordings, withNotice, type RecordAuto, type Service } from "../lib/recordings";
import { saveSettings, useApp } from "../lib/store";
import { Picker, Segmented, Toggle } from "./Controls";
import { ArrowRightIcon } from "./Icons";
import { KeyConnect } from "./GeminiKeyConnect";
import { RecordPreview } from "./Previews";
import { PromptLibrary, usePrompts } from "./Prompts";
import { toast } from "./Toast";

/** The API key of a service: its last characters, or null. */
export function useServiceKey(service: Service) {
  const google = useFeatures((s) => (s.translate?.hasKey ? s.translate.keyHint ?? "set" : null));
  const openAi = useRecordings((s) => s.openaiHint);
  return service === "google" ? google : openAi;
}

const AUTO: { value: RecordAuto; label: string; detail: string }[] = [
  { value: "off", label: "Off", detail: "You press Record." },
  { value: "meetings", label: "Meetings", detail: "Calls during a meeting in your calendar record themselves." },
  { value: "calls", label: "Every call", detail: "Every call that uses Hush AI Microphone records itself." },
];

function Row({ title, detail, children, stack }: { title: string; detail?: ReactNode; children?: ReactNode; stack?: boolean }) {
  return (
    <div className={stack ? "space-y-2.5 py-3.5" : "flex items-center justify-between gap-4 py-3.5"}>
      <div className="min-w-0">
        <div className="text-[14px] font-[560]">{title}</div>
        {detail && <div className="mt-0.5 text-[13px] leading-snug text-muted">{detail}</div>}
      </div>
      {children}
    </div>
  );
}

export function RecordingOptions() {
  const settings = useApp((s) => s.settings)!;
  const platform = useApp((s) => s.platform);
  const service = settings.recordService ?? "google";
  const key = useServiceKey(service);
  const auto = settings.recordAuto ?? "off";
  const prompts = usePrompts();
  const [connect, setConnect] = useState(false);
  const [library, setLibrary] = useState(false);
  const names = SERVICES[service];
  const calendar = useFeatures((s) => !!s.calendar?.connected);
  const about = AUTO.find((a) => a.value === auto)!.detail;

  return (
    <>
      <Row title="Record by itself" detail={auto === "meetings" && !calendar ? "Connect your calendar in Meetings first." : about} stack>
        <Segmented size="sm" label="Record by itself" value={auto} options={AUTO} onChange={(recordAuto) => (recordAuto === "off" ? saveSettings({ recordAuto }) : withNotice(() => saveSettings({ recordAuto })))} />
        <RecordPreview auto={auto} />
      </Row>
      <Row title="Transcripts and insights by" detail={`${names.transcriber}, with your own ${names.name} API key. Only speech is sent, about $${(names.perMinute * 60).toFixed(2)} an hour.`} stack>
        <Segmented size="sm" label="Transcripts and insights by" value={service} options={(Object.keys(SERVICES) as Service[]).map((value) => ({ value, label: SERVICES[value].name }))} onChange={(recordService) => saveSettings({ recordService })} />
        <div className="flex items-center justify-between gap-2 pl-1 text-[13px]">
          <span className={key ? "text-ink-2" : "text-muted"}>{key ? <>Key ends in <b className="font-semibold">{key}</b></> : `No ${names.name} key yet`}</span>
          <span className="flex gap-1">
            {/* The Google key also belongs to Live Translate, and is removed there. */}
            {key && service === "openAi" && (
              <button
                className="btn btn-ghost btn-sm h-8 px-3 text-[13px] text-muted"
                onClick={async () => {
                  await recordings.openaiRemoveKey();
                  toast("Your OpenAI key is removed from this computer.");
                }}
              >
                Remove
              </button>
            )}
            <button className="btn btn-soft btn-sm h-8 px-3 text-[13px]" onClick={() => setConnect(true)}>
              {key ? "Change" : "Add key"}
            </button>
          </span>
        </div>
      </Row>
      <Row title="Do both after each recording" detail={key ? "The transcript and your default insight are ready a moment after you hang up." : `Needs your ${names.name} key.`}>
        <Toggle label="Do both after each recording" on={!!settings.recordProcess && !!key} disabled={!key} onChange={(recordProcess) => saveSettings({ recordProcess })} />
      </Row>
      <Row title="Insight model" detail={settings.insightStrong ? `${names.strong}: reads more between the lines, costs more.` : `${names.quick}: fast, and costs next to nothing.`}>
        <div className="w-[164px] shrink-0">
          <Segmented size="sm" label="Insight model" value={settings.insightStrong ? "strong" : "quick"} options={[{ value: "quick", label: "Quick" }, { value: "strong", label: "Strong" }]} onChange={(v) => saveSettings({ insightStrong: v === "strong" })} />
        </div>
      </Row>
      <button className="group flex w-full cursor-pointer items-center justify-between gap-4 py-3.5 text-left" onClick={() => setLibrary(true)}>
        <span className="min-w-0">
          <span className="block text-[14px] font-[560]">Insight prompts</span>
          <span className="mt-0.5 block truncate text-[13px] text-muted">Default: {prompts.find((p) => p.id === (settings.insightPrompt ?? "notes"))?.name ?? "Meeting notes"} · write your own</span>
        </span>
        <ArrowRightIcon size={16} className="shrink-0 text-muted transition-transform group-hover:translate-x-0.5" />
      </button>
      <Row title="Keep recordings" detail="Starred ones always stay.">
        <div className="w-[150px] shrink-0">
          <Picker
            label="Keep recordings"
            items={[{ id: "0", label: "Always" }, { id: "90", label: "90 days" }, { id: "30", label: "30 days" }, { id: "7", label: "7 days" }]}
            value={String(settings.recordKeepDays ?? 0)}
            onChange={(days) => saveSettings({ recordKeepDays: Number(days) })}
          />
        </div>
      </Row>
      {platform === "macos" && <p className="py-3 text-[12px] leading-snug text-muted">On a Mac, Hush hears the others only when your call plays through Hush AI Speaker.</p>}
      <KeyConnect service={service} use="recordings" open={connect} onClose={() => setConnect(false)} />
      <AnimatePresence>{library && <PromptLibrary onClose={() => setLibrary(false)} />}</AnimatePresence>
    </>
  );
}
