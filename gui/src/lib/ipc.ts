/**
 * IPC layer: listens for daemon events forwarded by the Tauri backend and
 * exposes command sending. Wire shape mirrors netpulse-common protocol.rs:
 *   Event   = { event: "snapshot" | "paused" | "alert" | "hello" | "reply", data }
 *   Command = { cmd: "subscribe" | "set_paused" | ... , data? }
 */
import { listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { netstate, pushSnapshot, applyTheme } from "./store.svelte";

export interface NetEvent {
  event: "snapshot" | "paused" | "alert" | "hello" | "reply";
  data: unknown;
}

type CommandObj = Record<string, unknown>;

function command(name: string, data?: unknown): CommandObj {
  return data === undefined ? { cmd: name } : { cmd: name, data };
}

export async function sendCommand(cmd: CommandObj): Promise<void> {
  try {
    await invoke("daemon_command", { cmd });
  } catch (e) {
    console.warn("daemon_command failed:", e);
  }
}

export const pause = () => sendCommand(command("set_paused", true));
export const resume = () => sendCommand(command("set_paused", false));

export function initIpc(): void {
  applyTheme(netstate.theme); // restore theme before first paint of content

  listen<NetEvent>("netpulse-event", (e) => {
    const ev = e.payload;
    switch (ev.event) {
      case "snapshot":
        pushSnapshot(ev.data as Parameters<typeof pushSnapshot>[0]);
        break;
      case "paused": {
        const d = ev.data as { paused: boolean };
        netstate.paused = d.paused;
        break;
      }
      case "hello":
        // Daemon restart: re-acknowledge paused state.
        netstate.paused = (ev.data as { paused: boolean }).paused;
        break;
      case "reply":
        console.debug("daemon reply:", ev.data);
        break;
      case "alert":
        // Alerts render via notifications later (phase 4).
        console.info("alert:", ev.data);
        break;
    }
  });

  listen<{ connected: boolean }>("netpulse-status", (e) => {
    netstate.connected = e.payload.connected;
  });
}
