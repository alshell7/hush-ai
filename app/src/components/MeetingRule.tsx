// What Hush does differently for one meeting: record it or not, and which insight to make.
import { AnimatePresence } from "motion/react";
import { useState } from "react";
import type { Meeting } from "../lib/features";
import { series, setRule, withNotice } from "../lib/recordings";
import { useApp } from "../lib/store";
import { Segmented } from "./Controls";
import { SlidersIcon } from "./Icons";
import { Modal } from "./Modal";
import { PromptPicker } from "./Prompts";
import { RecordDot } from "./Record";

export function MeetingRuleButton({ meeting, quiet }: { meeting: Meeting; quiet?: boolean }) {
  const settings = useApp((s) => s.settings);
  const [open, setOpen] = useState(false);
  const rule = settings?.meetingRules?.[series(meeting.id)];
  const auto = settings?.recordAuto ?? "off";
  const records = rule?.record ?? (auto === "calls" || (auto === "meetings" && !!meeting.app));
  return (
    <>
      <button
        className={`btn btn-ghost btn-icon h-8 w-8 shrink-0 transition-opacity ${quiet && !rule ? "opacity-0 focus-visible:opacity-100 group-hover:opacity-100" : ""}`}
        title={records ? "Hush records this meeting" : "Recording and insights for this meeting"}
        aria-label={`Recording and insights for ${meeting.title}`}
        onClick={() => setOpen(true)}
      >
        {records ? <RecordDot size={9} /> : <SlidersIcon size={16} />}
      </button>
      <AnimatePresence>
        {open && (
          <Modal title={meeting.title} onClose={() => setOpen(false)}>
            <p className="-mt-3 mb-5 text-[13px] text-muted">For this meeting, every time it repeats.</p>
            <div className="mb-2 text-[14px] font-[580]">Record</div>
            <Segmented
              size="sm"
              label="Record this meeting"
              value={rule?.record === true ? "yes" : rule?.record === false ? "no" : "default"}
              options={[
                { value: "default", label: "Default", hint: auto === "off" ? "Only when you press Record." : auto === "meetings" ? "Like every meeting with a call link." : "Like every call." },
                { value: "yes", label: "Always", hint: "Starts when your call starts, and stops when you hang up." },
                { value: "no", label: "Never", hint: "Hush does not start by itself. You still can." },
              ]}
              onChange={(value) => (value === "yes" ? withNotice(() => setRule(meeting.id, { record: true })) : setRule(meeting.id, { record: value === "no" ? false : null }))}
            />
            <div className="mb-2 mt-5 text-[14px] font-[580]">Insight</div>
            <PromptPicker label="Insight for this meeting" fallback value={rule?.prompt ?? null} onChange={(prompt) => setRule(meeting.id, { prompt })} />
          </Modal>
        )}
      </AnimatePresence>
    </>
  );
}
