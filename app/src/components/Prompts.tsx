// Prompts for insights: choosing one, and writing your own.
import { useState } from "react";
import { allPrompts, deletePrompt, savePrompt, useRecordings, type Preset, type Prompt } from "../lib/recordings";
import { saveSettings, useApp } from "../lib/store";
import { Picker } from "./Controls";
import { CopyIcon, PencilIcon, PlusIcon, SparkleIcon, TrashIcon } from "./Icons";
import { Modal } from "./Modal";

export function usePrompts() {
  const settings = useApp((s) => s.settings);
  const presets = useRecordings((s) => s.presets);
  return allPrompts(settings, presets);
}

export function PromptPicker({ value, onChange, label, fallback }: { value: string | null; onChange: (id: string | null) => void; label: string; /** Adds "Default (…)" as the first choice. */ fallback?: boolean }) {
  const prompts = usePrompts();
  const standard = useApp((s) => s.settings?.insightPrompt ?? "notes");
  const name = prompts.find((p) => p.id === standard)?.name ?? "Meeting notes";
  const items = prompts.map((p) => ({ id: p.id, label: p.name, note: p.note }));
  return (
    <Picker
      label={label}
      icon={<SparkleIcon size={15} />}
      items={fallback ? [{ id: "", label: `Default · ${name}` }, ...items] : items}
      value={value ?? (fallback ? "" : standard)}
      onChange={(id) => onChange(id || null)}
    />
  );
}

/** Every prompt: pick the default, write your own, start from a preset. */
export function PromptLibrary({ onClose }: { onClose: () => void }) {
  const prompts = usePrompts();
  const settings = useApp((s) => s.settings)!;
  const standard = settings.insightPrompt ?? "notes";
  const [editing, setEditing] = useState<Prompt | null>(null);
  const fresh = (from?: Preset): Prompt => ({ id: `own-${Date.now()}`, name: from ? `${from.name} (mine)` : "", text: from?.text ?? "" });

  return (
    <Modal title={editing ? (settings.prompts?.some((p) => p.id === editing.id) ? "Edit prompt" : "New prompt") : "Insight prompts"} onClose={() => (editing ? setEditing(null) : onClose())} wide>
      {editing ? (
        <Editor prompt={editing} onDone={() => setEditing(null)} />
      ) : (
        <>
          <p className="-mt-2 mb-3 text-[13px] leading-snug text-muted">The default runs on every meeting that has no prompt of its own. All of them can run on any recording.</p>
          <ul className="scroll -mr-2 max-h-[46vh] space-y-1 pr-2">
            {prompts.map((p) => {
              const own = p.note === "Your prompt";
              const chosen = p.id === standard;
              return (
                <li key={p.id} className="group flex items-center gap-3 rounded-2xl px-2.5 py-2 transition-colors hover:bg-[rgba(30,27,24,.035)]">
                  <button role="radio" aria-checked={chosen} aria-label={`Use ${p.name} by default`} onClick={() => saveSettings({ insightPrompt: p.id })} className="flex min-w-0 flex-1 cursor-pointer items-center gap-3 text-left">
                    <span className="grid h-[18px] w-[18px] shrink-0 place-items-center rounded-full bg-white" style={{ boxShadow: chosen ? "inset 0 0 0 5.5px var(--h-ink)" : "inset 0 0 0 1.5px var(--h-line-2)" }} />
                    <span className="min-w-0">
                      <span className="flex items-center gap-1.5 text-[14px] font-[580]">
                        <span className="truncate">{p.name}</span> {chosen && <span className="chip h-5 px-2 text-[11px]">Default</span>}
                      </span>
                      <span className="block truncate text-[12px] text-muted">{own ? p.text : p.note}</span>
                    </span>
                  </button>
                  <span className="flex shrink-0 opacity-0 transition-opacity focus-within:opacity-100 group-hover:opacity-100">
                    {own ? (
                      <>
                        <button className="btn btn-ghost btn-icon h-8 w-8" aria-label={`Edit ${p.name}`} title="Edit" onClick={() => setEditing({ id: p.id, name: p.name, text: p.text })}>
                          <PencilIcon size={15} />
                        </button>
                        <button className="btn btn-ghost btn-icon h-8 w-8 hover:text-red" aria-label={`Delete ${p.name}`} title="Delete" onClick={() => deletePrompt(p.id)}>
                          <TrashIcon size={15} />
                        </button>
                      </>
                    ) : (
                      <button className="btn btn-ghost btn-icon h-8 w-8" aria-label={`Start from ${p.name}`} title="Copy and change" onClick={() => setEditing(fresh(p))}>
                        <CopyIcon size={15} />
                      </button>
                    )}
                  </span>
                </li>
              );
            })}
          </ul>
          <button className="btn btn-soft btn-sm mt-3" onClick={() => setEditing(fresh())}>
            <PlusIcon size={15} /> Write your own
          </button>
        </>
      )}
    </Modal>
  );
}

const LONGEST = 2000;

function Editor({ prompt, onDone }: { prompt: Prompt; onDone: () => void }) {
  const [name, setName] = useState(prompt.name);
  const [text, setText] = useState(prompt.text);
  const ready = name.trim() && text.trim().length > 5;
  return (
    <form
      className="space-y-3"
      onSubmit={(e) => {
        e.preventDefault();
        if (!ready) return;
        savePrompt({ id: prompt.id, name: name.trim(), text: text.trim() });
        onDone();
      }}
    >
      <input autoFocus aria-label="Name" value={name} maxLength={40} onChange={(e) => setName(e.target.value)} placeholder="Name, like “Weekly client call”" className="field h-10 w-full text-[14px]" />
      <textarea
        aria-label="What Hush should write"
        value={text}
        maxLength={LONGEST}
        onChange={(e) => setText(e.target.value)}
        placeholder={"What should Hush find in the call?\n\nFor example: List what the client is unhappy about, each with a short quote. Then the two things I should do this week."}
        className="field h-[220px] w-full resize-none py-3 text-[13px] leading-relaxed"
      />
      <p className="text-[12px] leading-snug text-muted">
        Say what you want; Hush adds the rest for you: keep to the facts, stay brief, keep names, numbers and doubts, answer in the call's language. {text.length > 900 && "Shorter prompts cost less and often work better."}
      </p>
      <div className="flex justify-end gap-2">
        <button type="button" className="btn btn-ghost btn-sm" onClick={onDone}>
          Cancel
        </button>
        <button className="btn btn-primary btn-sm" disabled={!ready}>
          Save prompt
        </button>
      </div>
    </form>
  );
}
