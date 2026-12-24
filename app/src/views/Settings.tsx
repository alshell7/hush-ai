// Settings, as a panel that slides over the main screen.
import { AnimatePresence, motion } from "motion/react";
import { createPortal } from "react-dom";
import { useCallback, useEffect, useState } from "react";
import { GeminiKeyConnect } from "../components/GeminiKeyConnect";
import { DevicePicker, Segmented, Spinner, Tip, Toggle } from "../components/Controls";
import { TheirVoiceButton } from "../components/TranslateCard";
import { CheckIcon, CloseIcon, ExternalIcon, GitHubIcon, HeadphonesIcon, InfoIcon } from "../components/Icons";
import { Wordmark } from "../components/Mochi";
import { EchoPreview, LoginPreview, MicPreview, OverlayChoice, SharingPreview } from "../components/Previews";
import { ModelDownload } from "../components/ModelDownload";
import { RecordingOptions } from "../components/RecordingOptions";
import { toast } from "../components/Toast";
import { ENGINES, LICENSE_URL, useEngineOrder } from "../lib/engines";
import { api, formatBytes, isTauri, openUrl, type Engine } from "../lib/ipc";
import { features, setFeatures, TRANSLATE_SHORTCUT, useFeatures, type TranslateModel } from "../lib/features";
import { saveSettings, setStore, useApp } from "../lib/store";
import { checkForUpdate } from "../lib/updater";

const REPO = "https://github.com/alshell7/hush-ai";

export function SettingsPanel({ open, onClose }: { open: boolean; onClose: () => void }) {
  useEffect(() => {
    if (!open) return;
    const key = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [open, onClose]);

  return createPortal(
    <AnimatePresence>
      {open && (
        <motion.div className="fixed inset-0 z-30" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
          <div className="absolute inset-0 bg-[rgba(30,27,24,.16)]" onClick={onClose} />
          <motion.aside
            role="dialog"
            aria-label="Settings"
            initial={{ x: 40, opacity: 0 }}
            animate={{ x: 0, opacity: 1 }}
            exit={{ x: 40, opacity: 0 }}
            transition={{ type: "spring", stiffness: 340, damping: 34 }}
            className="sheet absolute bottom-3 right-3 top-3 flex w-[430px] flex-col overflow-clip"
          >
            <div className="flex items-center justify-between px-6 pb-3 pt-5">
              <h2 className="text-[20px] font-[650] tracking-[-0.025em]">Settings</h2>
              <button className="btn btn-ghost btn-icon h-9 w-9" aria-label="Close settings" onClick={onClose}>
                <CloseIcon size={18} />
              </button>
            </div>
            <div className="scroll min-h-0 flex-1 px-6 pt-1">
              <SettingsBody />
            </div>
          </motion.aside>
        </motion.div>
      )}
    </AnimatePresence>,
    document.body,
  );
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="mb-6">
      <h3 className="eyebrow mb-2 px-1">{title}</h3>
      <div className="divide-y divide-[var(--h-line)] rounded-3xl bg-white px-4" style={{ boxShadow: "inset 0 0 0 1px var(--h-line)" }}>
        {children}
      </div>
    </section>
  );
}

function Row({ title, detail, preview, children }: { title: string; detail?: React.ReactNode; preview?: React.ReactNode; children?: React.ReactNode }) {
  return (
    <div className="py-3.5">
      <div className="flex items-center justify-between gap-4">
        <div className="min-w-0">
          <div className="text-[14px] font-[560]">{title}</div>
          {detail && <div className="mt-0.5 text-[13px] leading-snug text-muted">{detail}</div>}
        </div>
        {children}
      </div>
      {preview}
    </div>
  );
}

function SettingsBody() {
  const settings = useApp((s) => s.settings)!;
  const engine = useApp((s) => s.engine)!;
  const models = useApp((s) => s.models);
  const engineOrder = useEngineOrder();
  const [adding, setAdding] = useState<Engine | null>(null);
  const devices = useApp((s) => s.devices);
  const vmic = useApp((s) => s.vmic);
  const platform = useApp((s) => s.platform);
  const version = useApp((s) => s.version);
  const [autostart, setAutostart] = useState<boolean | null>(null);
  const [checking, setChecking] = useState(false);

  useEffect(() => {
    if (!isTauri) return setAutostart(false);
    import("@tauri-apps/plugin-autostart").then(({ isEnabled }) => isEnabled().then(setAutostart));
  }, []);

  const setLaunch = async (on: boolean) => {
    setAutostart(on);
    if (!isTauri) return;
    const { enable, disable } = await import("@tauri-apps/plugin-autostart");
    await (on ? enable() : disable()).catch((e) => toast(String(e), "error"));
  };

  const check = async () => {
    setChecking(true);
    try {
      const result = await checkForUpdate(true);
      toast(result === "available" ? "Update downloaded. Restart to finish." : "Hush AI is up to date.");
    } catch (e) {
      toast(`Could not check for updates: ${e}`, "error");
    } finally {
      setChecking(false);
    }
  };

  return (
    <>
      <Section title="General">
        <Row title="Open at login" detail="Recommended. Hush is ready when a call starts, so you never have to remember it." preview={<LoginPreview on={!!autostart} />}>
          <Toggle label="Open at login" on={!!autostart} disabled={autostart === null} onChange={setLaunch} />
        </Row>
        <Row title="Install updates automatically" detail={`Version ${version}`}>
          <Toggle label="Install updates" on={settings.checkUpdates} onChange={(checkUpdates) => saveSettings({ checkUpdates })} />
        </Row>
        <Row title="Check for updates">
          <button className="btn btn-soft btn-sm" disabled={checking} onClick={check}>
            {checking ? <Spinner size={14} /> : null} Check now
          </button>
        </Row>
      </Section>

      <Section title="Quick controls">
        <Row title="Show Hush as" preview={<OverlayChoice value={settings.overlay ?? "notch"} onChange={(overlay) => saveSettings({ overlay })} />} />
        <Row title="Hide from screen sharing" detail="Hush stays out of screenshots, screen sharing and screen recordings." preview={<SharingPreview hidden={!!settings.hideFromCapture} />}>
          <Toggle label="Hide from screen sharing" on={!!settings.hideFromCapture} onChange={(hideFromCapture) => saveSettings({ hideFromCapture })} />
        </Row>
      </Section>

      <Section title="Meeting recordings">
        <RecordingOptions />
      </Section>

      <Section title="Audio">
        <Row
          title="Microphone only when needed"
          detail={
            settings.onDemand
              ? "Hush opens your microphone when a call uses it and closes it a few seconds after. Between calls the light is off and Hush rests."
              : "Hush keeps your microphone open all the time. The microphone light stays on."
          }
          preview={<MicPreview onDemand={settings.onDemand ?? true} />}
        >
          <Toggle label="Microphone only when needed" on={settings.onDemand ?? true} onChange={(onDemand) => saveSettings({ onDemand })} />
        </Row>
        <Row
          title="Remove speaker echo"
          detail={
            platform === "macos"
              ? "On laptop speakers your microphone hears the other people too. Hush takes them out, so they do not hear themselves. For calls through Hush AI Speaker."
              : "On laptop speakers your microphone hears the other people too. Hush takes them out, so they do not hear themselves."
          }
          preview={<EchoPreview on={settings.echo ?? true} />}
        >
          <Toggle label="Remove speaker echo" on={settings.echo ?? true} onChange={(echo) => saveSettings({ echo })} />
        </Row>
        <div className="py-3.5">
          <div className="mb-2 text-[14px] font-[560]">Speakers for the microphone test</div>
          <DevicePicker
            label="Headphones"
            icon={<HeadphonesIcon size={17} />}
            devices={devices?.outputs ?? [{ name: null, label: "System default" }]}
            value={settings.output}
            onChange={(output) => saveSettings({ output })}
          />
        </div>
        {settings.engine === "reuse" ? (
          <div className="py-3.5">
            <div className="mb-2 flex items-center gap-1.5 text-[14px] font-[560]">
              Processing threads
              <Tip content="Automatic picks the fewest CPU threads that keep up, and adds more only when needed.">
                <span className="text-muted">
                  <InfoIcon size={15} />
                </span>
              </Tip>
            </div>
            <Segmented
              size="sm"
              label="Threads"
              value={String(settings.threads)}
              options={["0", "1", "2", "4", "8"].map((v) => ({ value: v, label: v === "0" ? `Automatic${engine.status === "on" && engine.engine === "reuse" && settings.threads === 0 ? ` (${engine.threads})` : ""}` : v }))}
              onChange={(v) => saveSettings({ threads: Number(v) })}
            />
          </div>
        ) : (
          <Row title="Processing threads" detail={`${ENGINES.deepFilter.name} runs on one thread.`} />
        )}
        {platform === "windows" && (
          <Row title="Audio priority" detail="Runs the model as a Windows “Pro Audio” task, so other apps do not interrupt your voice.">
            <Toggle label="Audio priority" on={settings.audioPriority} onChange={(audioPriority) => saveSettings({ audioPriority })} />
          </Row>
        )}
      </Section>

      <Section title="Hush AI Microphone">
        <Row title={vmic?.state === "ready" ? "Ready" : "Not set up"} detail={vmic?.detail}>
          {vmic?.state === "ready" && vmic.driver !== "pulse" && (
            <button
              className="btn btn-soft btn-sm"
              onClick={async () => {
                try {
                  setStore({ vmic: await api.vmicUninstall() });
                  toast(vmic.driver === "vb-cable" ? "VB-CABLE names restored." : "Hush AI Microphone removed.");
                } catch (e) {
                  toast(String(e), "error");
                }
              }}
            >
              {vmic.driver === "vb-cable" ? "Restore VB-CABLE names" : "Remove"}
            </button>
          )}
        </Row>
      </Section>

      <Section title="Voice models">
        {engineOrder.map((kind) => {
          const info = models?.[kind];
          const inUse = settings.engine === kind;
          return (
            <div key={kind} className="py-3.5">
              <div className="flex items-center justify-between gap-4">
                <div className="min-w-0">
                  <div className="flex items-center gap-2 text-[14px] font-[560]">
                    {ENGINES[kind].name}
                    {inUse && (
                      <span className="chip h-5 text-[11px] text-green" style={{ background: "rgba(31,157,114,.1)" }}>
                        In use
                      </span>
                    )}
                  </div>
                  <div className="mt-0.5 text-[13px] leading-snug text-muted">{info?.installed ? `Installed · ${formatBytes(info.size)}` : "Not downloaded"}</div>
                </div>
                {info?.installed ? (
                  <button
                    className="btn btn-soft btn-sm"
                    onClick={async () => {
                      setStore({ models: await api.removeModel(kind) });
                      toast(inUse ? "Voice model removed. Download it again to use Hush." : "Voice model removed.");
                    }}
                  >
                    Remove
                  </button>
                ) : (
                  adding !== kind && (
                    <button className="btn btn-soft btn-sm" onClick={() => setAdding(kind)}>
                      Download
                    </button>
                  )
                )}
              </div>
              {!info?.installed && adding === kind && <ModelDownload engine={kind} />}
            </div>
          );
        })}
        <Row title="Model license">
          <button className="btn btn-ghost btn-sm" onClick={() => openUrl(LICENSE_URL)}>
            View <ExternalIcon size={14} />
          </button>
        </Row>
      </Section>

      <TranslateSettings />

      <Section title="About">
        <div className="flex items-center justify-between py-4">
          <Wordmark size={24} />
          <span className="text-[13px] text-muted">v{version}</span>
        </div>
        <Row title="Open source" detail="Apache-2.0 app and engine. Star it, report bugs, send ideas.">
          <button className="btn btn-soft btn-sm" onClick={() => openUrl(REPO)}>
            <GitHubIcon size={15} /> GitHub
          </button>
        </Row>
        <Row title="Quit Hush AI" detail={platform === "macos" ? "Your calls go back to your normal microphone and speakers until you open Hush again." : "Hush AI Microphone goes silent until you open Hush again."}>
          <button className="btn btn-soft btn-sm" onClick={() => api.quit()}>
            Quit
          </button>
        </Row>
      </Section>
    </>
  );
}

const MODELS_PAGE = "https://ai.google.dev/gemini-api/docs/models";

/** Which Gemini model translates: Google's live translation models, or any model ID. */
function ModelChoice({ hasKey }: { hasKey: boolean }) {
  const current = useApp((s) => s.settings?.translateModel ?? "");
  const [models, setModels] = useState<TranslateModel[]>([]);
  const [typing, setTyping] = useState(false);
  const [text, setText] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    features.translateModels().then(setModels, () => undefined);
  }, []);
  const custom = !!current && models.length > 0 && !models.some((m) => m.id === current);

  const choose = async (id: string) => {
    if (busy || id === current) return;
    setBusy(id);
    setError(null);
    try {
      const saved = await features.translateSetModel(id);
      setStore({ settings: saved });
      setTyping(false);
      setText("");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(null);
    }
  };

  const option = (id: string, name: string, note: string) => {
    const active = id === current;
    return (
      <button
        key={id}
        role="radio"
        aria-checked={active}
        disabled={!!busy}
        onClick={() => choose(id)}
        className="flex w-full items-center gap-3 rounded-2xl px-3 py-2.5 text-left transition-colors hover:bg-[rgba(30,27,24,.03)]"
        style={{ boxShadow: active ? "inset 0 0 0 1.5px var(--h-ink)" : "inset 0 0 0 1px var(--h-line-2)" }}
      >
        <span className="min-w-0 flex-1">
          <span className="block truncate text-[13px] font-[600]">{name}</span>
          <span className="block truncate text-[12px] text-muted">{note}</span>
        </span>
        {busy === id ? <Spinner size={14} /> : active ? <CheckIcon size={15} /> : null}
      </button>
    );
  };

  return (
    <div className="py-3.5">
      <div className="mb-2 flex items-center justify-between">
        <span className="text-[14px] font-[560]">Gemini model</span>
        <button className="btn btn-ghost btn-sm h-7 px-2 text-[12px] text-muted" onClick={() => openUrl(MODELS_PAGE)}>
          All models <ExternalIcon size={12} />
        </button>
      </div>
      <div role="radiogroup" aria-label="Gemini model" className="space-y-1.5">
        {models.map((m) => option(m.id, m.name, m.note))}
        {custom && option(current, current, "Your own choice")}
      </div>
      {typing ? (
        <div className="mt-2 flex gap-2">
          <input
            autoFocus
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && text.trim() && choose(text)}
            placeholder="gemini-…-live-translate"
            aria-label="Gemini model ID"
            spellCheck={false}
            className="field h-9 min-w-0 flex-1 text-[13px]"
          />
          <button className="btn btn-soft btn-sm h-9" disabled={!text.trim() || !!busy} onClick={() => choose(text)}>
            {busy === text ? <Spinner size={13} /> : null} Use
          </button>
        </div>
      ) : (
        <button className="btn btn-ghost btn-sm mt-1.5 h-8 px-3 text-[12px]" onClick={() => setTyping(true)}>
          Use another model ID
        </button>
      )}
      {error && <div className="mt-2 rounded-xl bg-[#fdecea] px-3 py-2 text-[12px] leading-snug text-red">{error}</div>}
      <p className="mt-2 text-[12px] leading-snug text-muted">{hasKey ? "Hush checks the model with Google before it switches. It must support live translation." : "Add your key first, so Hush can check a model with Google."}</p>
    </div>
  );
}

function TranslateSettings() {
  const info = useFeatures((s) => s.translate);
  const settings = useApp((s) => s.settings);
  const [keyOpen, setKeyOpen] = useState(false);
  const closeKey = useCallback(() => setKeyOpen(false), []);
  if (!info) return null;
  return (
    <Section title="Live Translate">
      <Row title="Gemini API key" detail={info.hasKey ? `Saved on this computer · ends in ${info.keyHint}` : "Live Translate needs your own key from Google."}>
        <div className="flex shrink-0 gap-1.5">
          <button className="btn btn-soft btn-sm" onClick={() => setKeyOpen(true)}>
            {info.hasKey ? "Change" : "Add key"}
          </button>
          {info.hasKey && (
            <button
              className="btn btn-ghost btn-sm"
              onClick={async () => {
                setFeatures({ translate: await features.translateRemoveKey() });
                toast("Gemini API key removed from this computer.");
              }}
            >
              Remove
            </button>
          )}
        </div>
      </Row>
      <GeminiKeyConnect open={keyOpen} onClose={closeKey} />
      <ModelChoice hasKey={info.hasKey} />
      <Row title="Ask before starting" detail="A reminder that voices go to Google.">
        <Toggle label="Ask before starting" on={settings?.translateAsk ?? true} onChange={(translateAsk) => saveSettings({ translateAsk })} />
      </Row>
      <Row title="Keep conversations" detail="Both sides, in both languages, grouped by meeting. On this computer only.">
        <Toggle label="Keep conversations" on={settings?.translateHistory ?? true} onChange={(translateHistory) => saveSettings({ translateHistory })} />
      </Row>
      <Row title="Their voice" detail="Hush AI Speaker: clean their voice and choose what you hear.">
        <TheirVoiceButton />
      </Row>
      <Row title="Shortcut" detail="Turns Live Translate on and off, in any app, in the directions you chose.">
        <kbd className="chip font-sans">{TRANSLATE_SHORTCUT}</kbd>
      </Row>
    </Section>
  );
}
