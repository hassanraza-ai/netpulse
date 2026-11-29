/**
 * Global reactive state (Svelte 5 runes in a module) + the live chart ring
 * buffer. Chart data is deliberately *not* deep-reactive: uPlot updates by
 * direct mutation + setData, which is far cheaper than proxy tracking.
 */

export interface IfRate {
  ifindex: number;
  name: string;
  rx_bps: number;
  tx_bps: number;
}

export interface ProcRate {
  pid: number;
  name: string;
  rx_bps: number;
  tx_bps: number;
  rx_bytes_total: number;
  tx_bytes_total: number;
}

export interface Snapshot {
  ts_ms: number;
  rx_bps_total: number;
  tx_bps_total: number;
  processes: ProcRate[];
  interfaces: IfRate[];
}

export interface ConnectionInfo {
  pid: number;
  name: string;
  proto: "tcp" | "udp";
  family: "ipv4" | "ipv6";
  laddr: string;
  lport: number;
  raddr: string;
  rport: number;
  state: string;
  inode: number;
}

export interface HistoryPoint {
  ts_ms: number;
  rx: number;
  tx: number;
}

export interface ProcessHistoryPoint {
  ts_ms: number;
  pid: number;
  name: string;
  rx: number;
  tx: number;
}

export interface HistoryData {
  query: { since_ts_ms: number; until_ts_ms: number; granularity: string };
  series: HistoryPoint[];
  per_process: ProcessHistoryPoint[];
}

export interface AlertSettings {
  monthly_quota_gb: number | null;
  app_caps: [string, number][];
  spike_speed_mbps: number | null;
  spike_window_mb: number | null;
  retention_days: number;
}

export interface Alert {
  id: number;
  kind: { type: string; percent?: number; pid?: number; name?: string };
  message: string;
}

export type Tab = "dashboard" | "connections" | "history" | "settings";

export const netstate = $state({
  connected: false,
  paused: false,
  snapshot: null as Snapshot | null,
  unitsBits: false,
  theme: (localStorage.getItem("np-theme") ?? "dark") as "dark" | "light",
  tab: "dashboard" as Tab,
  connections: [] as ConnectionInfo[],
  settings: null as AlertSettings | null,
  alerts: [] as Alert[],
  history: null as HistoryData | null,
});

/// Ring buffer for the live chart: last 120 seconds of totals.
export const CHART_POINTS = 120;
export const chart = {
  ts: [] as number[],
  rx: [] as number[],
  tx: [] as number[],
  dirty: false,
};

export function pushSnapshot(s: Snapshot) {
  netstate.snapshot = s;
  chart.ts.push(s.ts_ms);
  chart.rx.push(s.rx_bps_total);
  chart.tx.push(s.tx_bps_total);
  if (chart.ts.length > CHART_POINTS) {
    chart.ts.shift();
    chart.rx.shift();
    chart.tx.shift();
  }
  chart.dirty = true;
}

export function applyTheme(theme: "dark" | "light") {
  netstate.theme = theme;
  document.documentElement.dataset.theme = theme;
  localStorage.setItem("np-theme", theme);
}
