// What noise cancellation is doing, in one place for the main window, the widget and the notch.
import type { EngineState, EngineStatus, Settings } from "./ipc";

/** "ready": on, with the microphone closed until an app uses Hush AI Microphone. */
export type Shown = EngineStatus | "ready";

/** A session can run with noise cancellation off (a pass-through, or Live Translate alone):
 * the setting says whether noise cancellation is on, the session says how it goes. */
export function shownStatus(settings: Settings, engine: EngineState): Shown {
  if (!settings.enabled) return "off";
  // The switch was just pressed; the session follows in a moment.
  if (engine.status === "off" || (engine.status === "on" && engine.noise === false)) return "starting";
  return engine.status === "on" && engine.standby ? "ready" : engine.status;
}

/** On, whether or not an app listens at the moment. */
export const isWorking = (status: Shown) => status === "on" || status === "ready" || status === "starting";
