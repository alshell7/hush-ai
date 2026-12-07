// What they heard: the last few seconds of the microphone and of exactly what the meeting received.
// Kept in memory on this computer; files appear only when the user asks for one.
import { useEffect, useRef, useState } from "react";
import { Segmented, Toggle } from "./Controls";
import { toast } from "./Toast";
import { mediaUrl } from "../lib/features";
import { api, type HeardSnapshot } from "../lib/ipc";
import { saveSettings, useApp } from "../lib/store";

function level(db: number) {
  return db <= -119 ? "silent" : `${db.toFixed(0)} dBFS`;
}

export function HeardCard() {
  const settings = useApp((s) => s.settings);
  const [snapshot, setSnapshot] = useState<HeardSnapshot | null>(null);
  const [busy, setBusy] = useState<"mic" | "sent" | null>(null);
  const audio = useRef<HTMLAudioElement | null>(null);

  useEffect(() => {
    return () => {
      audio.current?.pause();
    };
  }, []);

  if (!settings) return null;

  const play = async (which: "mic" | "sent") => {
    setBusy(which);
    try {
      const taken = await api.heardSnapshot();
      const path = which === "mic" ? taken.micPath : taken.sentPath;
      if (!path || taken.seconds < 0.2) {
        toast("Nothing recorded yet. Keep the last few seconds on, take a call, and come back.");
        return;
      }
      setSnapshot(taken);
      const url = await mediaUrl(path);
      if (!audio.current) {
        audio.current = new Audio();
      }
      audio.current.pause();
      audio.current.src = url;
      await audio.current.play();
    } catch (e) {
      toast(String(e).split("\n")[0]);
    } finally {
      setBusy(null);
    }
  };

  const save = async (which: "mic" | "sent") => {
    try {
      const taken = snapshot ?? (await api.heardSnapshot());
      if (!taken.seconds) {
        toast("Take a snapshot first.");
        return;
      }
      const { save } = await import("@tauri-apps/plugin-dialog");
      const target = await save({
        defaultPath: which === "mic" ? "hush-microphone.wav" : "hush-what-they-heard.wav",
        filters: [{ name: "WAV", extensions: ["wav"] }],
      });
      if (!target) return;
      const saved = await api.heardSave(target, which);
      toast(`Saved ${saved.split("/").pop()}. It contains your voice — keep it private.`);
    } catch (e) {
      toast(String(e).split("\n")[0]);
    }
  };

  return (
    <>
      <div className="py-3.5">
        <div className="mb-1 text-[14px] font-[560]">Keep the last</div>
        <div className="mb-2.5 text-[13px] text-muted">
          In memory on this computer. Nothing is written to disk until you save it.
        </div>
        <Segmented
          size="sm"
          label="Seconds"
          value={String(settings.heardSeconds)}
          options={[10, 30, 60].map((v) => ({ value: String(v), label: `${v} s` }))}
          onChange={(v) => saveSettings({ heardSeconds: Number(v) })}
        />
      </div>
      <div className="flex flex-wrap items-center gap-2 py-3.5">
        <button className="btn btn-soft btn-sm" onClick={() => play("sent")} disabled={busy !== null}>
          {busy === "sent" ? <SpinnerInline /> : "Play what they heard"}
        </button>
        <button className="btn btn-ghost btn-sm" onClick={() => play("mic")} disabled={busy !== null}>
          {busy === "mic" ? <SpinnerInline /> : "Play my microphone"}
        </button>
        <button className="btn btn-ghost btn-sm" onClick={() => save("sent")}>
          Save
        </button>
        <button
          className="btn btn-ghost btn-sm"
          onClick={() => {
            void api.heardClear();
            setSnapshot(null);
            toast("Cleared.");
          }}
        >
          Clear
        </button>
      </div>
      {snapshot && snapshot.seconds > 0.2 && (
        <div className="pb-3.5 text-[13px] text-muted">
          Last {snapshot.seconds.toFixed(0)} s · room {level(snapshot.stats.micFloorDb)} →
          sent {level(snapshot.stats.sentFloorDb)} · peak {level(snapshot.stats.sentPeakDb)}
          {snapshot.stats.dropped > 0 ? ` · ${snapshot.stats.dropped} samples dropped` : ""}
        </div>
      )}
    </>
  );
}

function SpinnerInline() {
  return (
    <span className="inline-block h-3 w-3 animate-spin rounded-full border-2 border-current border-t-transparent" />
  );
}

/** The toggle for the recorder, so it is discoverable from the Audio section too. */
export function HeardToggle() {
  const settings = useApp((s) => s.settings);
  if (!settings) return null;
  return (
    <Toggle
      label="Keep what they heard"
      on={settings.heardEnabled}
      onChange={(heardEnabled) => saveSettings({ heardEnabled })}
    />
  );
}
