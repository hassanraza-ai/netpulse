<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import uPlot from "uplot";
  import "uplot/dist/uPlot.min.css";
  import { netstate, type HistoryData } from "../lib/store.svelte";
  import { queryHistory } from "../lib/ipc";
  import { formatBytes } from "../lib/format";

  type Gran = "hour" | "day" | "month";
  let gran = $state<Gran>("day");
  let range = $state(7); // days back
  let loading = $state(false);
  let picked = $state<number | null>(null); // pid filter for the table

  let container: HTMLDivElement;
  let up: uPlot | null = null;

  const data = $derived(netstate.history);
  const procNames = $derived.by(() => {
    const names = new Map<number, string>();
    if (data) for (const p of data.per_process) names.set(p.pid, p.name);
    return names;
  });
  const tableRows = $derived.by(() => {
    if (!data) return [];
    const rows = data.per_process.filter((r) => picked === null || r.pid === picked);
    return rows;
  });

  function fetch() {
    const until = Date.now();
    const since = until - range * 86_400_000;
    loading = true;
    void queryHistory(since, until, gran).finally(() => (loading = false));
  }

  function refreshChart(d: HistoryData | null): void {
    if (!container) return;
    if (!up) buildChart();
    if (!up || !d) return;
    const xs = d.series.map((s) => s.ts_ms / 1000);
    const rx = d.series.map((s) => s.rx);
    const tx = d.series.map((s) => s.tx);
    up.setData([xs, rx, tx], true);
  }

  const xLabels =
    (_u: uPlot, splits: number[]): (string | number | null)[] =>
      splits.map((t: number) => {
        const d = new Date(t * 1000);
        return gran === "hour"
          ? `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`
          : gran === "day"
            ? `${d.getDate()}/${d.getMonth() + 1}`
            : d.toLocaleDateString(undefined, { month: "short" });
      });

  const yLabels =
    (_u: uPlot, splits: number[]): (string | number | null)[] =>
      splits.map((t: number) => formatBytes(t));

  function buildChart(): void {
    if (!container) return;
    const cs = getComputedStyle(document.documentElement);
    const rx = cs.getPropertyValue("--rx").trim() || "#22d3ee";
    const tx = cs.getPropertyValue("--tx").trim() || "#a78bfa";
    const dim = cs.getPropertyValue("--text-dim").trim() || "#8b93a7";
    const hexA = (h: string, a: number) =>
      /^#[0-9a-fA-F]{6}$/.test(h) ? `${h}${Math.round(a * 255).toString(16).padStart(2, "0")}` : h;
    const opts: uPlot.Options = {
      width: container.clientWidth || 600,
      height: container.clientHeight || 220,
      legend: { show: true },
      cursor: { x: true, y: false },
      scales: { x: { time: true } },
      axes: [
        {
          stroke: dim,
          grid: { stroke: hexA(dim, 0.16), width: 1 },
          ticks: { show: false },
          values: xLabels,
        },
        {
          stroke: dim,
          grid: { stroke: hexA(dim, 0.16), width: 1 },
          ticks: { show: false },
          values: yLabels,
        },
      ],
      series: [
        {},
        {
          label: "rx",
          stroke: rx,
          fill: hexA(rx, 0.2),
          width: 2,
          spanGaps: true,
          value: (_u, v) => (v == null ? "—" : formatBytes(v)),
        },
        {
          label: "tx",
          stroke: tx,
          fill: hexA(tx, 0.2),
          width: 2,
          spanGaps: true,
          value: (_u, v) => (v == null ? "—" : formatBytes(v)),
        },
      ],
    };
    up?.destroy();
    up = new uPlot(opts, [[], [], []], container);
  }

  function exportCsv(): void {
    const d = netstate.history;
    if (!d) return;
    const lines = ["timestamp,rx_bytes,tx_bytes"];
    for (const s of d.series) {
      lines.push(`${new Date(s.ts_ms).toISOString()},${s.rx},${s.tx}`);
    }
    const blob = new Blob([lines.join("\n")], { type: "text/csv" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = `netpulse-${gran}-${range}d.csv`;
    a.click();
    URL.revokeObjectURL(a.href);
  }

  function onThemeChange(): void {
    // Rebuild on theme flip so chart colors follow the CSS tokens.
    buildChart();
    refreshChart(netstate.history);
  }

  $effect(() => {
    // rebuild when granularity/range/theme change
    void gran;
    void range;
    void netstate.theme;
    onThemeChange();
  });

  $effect(() => {
    refreshChart(data);
  });

  onMount(() => {
    fetch();
    const ro = new ResizeObserver(() => {
      if (up && container) up.setSize({ width: container.clientWidth, height: container.clientHeight });
    });
    ro.observe(container);
    return () => ro.disconnect();
  });

  onDestroy(() => up?.destroy());
</script>

<div class="head">
  <span class="title">History</span>
  <div class="controls">
    <select bind:value={gran} onchange={fetch}>
      <option value="hour">hourly</option>
      <option value="day">daily</option>
      <option value="month">monthly</option>
    </select>
    <select bind:value={range} onchange={fetch}>
      <option value={1}>24 h</option>
      <option value={7}>7 days</option>
      <option value={30}>30 days</option>
      <option value={90}>90 days</option>
    </select>
    <button onclick={fetch} disabled={loading}>{loading ? "…" : "refresh"}</button>
    <button onclick={exportCsv}>export CSV</button>
  </div>
</div>

<div class="card chart"><div class="plot" bind:this={container}></div></div>

<div class="card list">
  <div class="listhead">
    <span>Per-process usage {picked !== null ? `— pid ${picked}` : "(top processes)"}</span>
    {#if picked !== null}
      <button class="tiny" onclick={() => (picked = null)}>show all</button>
    {/if}
  </div>
  <div class="table">
    {#each tableRows as r (r.ts_ms + "-" + r.pid)}
      <div
        class="trow"
        role="button"
        tabindex="0"
        onclick={() => (picked = picked === r.pid ? null : r.pid)}
        onkeydown={(e) => e.key === "Enter" && (picked = picked === r.pid ? null : r.pid)}
      >
        <span class="when">{new Date(r.ts_ms).toLocaleString(undefined, {
          month: "short",
          day: "numeric",
          hour: gran === "hour" ? "2-digit" : undefined,
          minute: gran === "hour" ? "2-digit" : undefined,
        })}</span>
        <span class="pname">{r.name}</span>
        <span class="rx">▼ {formatBytes(r.rx)}</span>
        <span class="tx">▲ {formatBytes(r.tx)}</span>
      </div>
    {:else}
      <div class="empty">No data in range — the daemon stores 1-minute rollups.</div>
    {/each}
  </div>
</div>

<style>
  .head {
    display: flex;
    align-items: center;
    gap: 14px;
    padding: 4px 2px 8px;
  }
  .title {
    font-weight: 700;
    flex: 1;
  }
  .controls {
    display: flex;
    gap: 8px;
  }
  select {
    background: var(--card);
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 6px 10px;
  }
  .chart {
    height: 240px;
    padding: 10px;
    margin-bottom: 12px;
  }
  .plot {
    width: 100%;
    height: 100%;
  }
  .list {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .listhead {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 10px 14px 6px;
    color: var(--text-dim);
    font-size: 13px;
  }
  .tiny {
    font-size: 11px;
    padding: 2px 8px;
  }
  .table {
    overflow: auto;
    padding: 0 8px 8px;
  }
  .trow {
    display: grid;
    grid-template-columns: 150px 1fr 130px 130px;
    gap: 10px;
    padding: 6px 10px;
    border-radius: 8px;
    cursor: pointer;
    font-variant-numeric: tabular-nums;
  }
  .trow:hover {
    background: rgba(127, 127, 127, 0.08);
  }
  .when {
    color: var(--text-dim);
    font-size: 12px;
  }
  .pname {
    font-weight: 600;
  }
  .rx {
    color: var(--rx);
    text-align: right;
  }
  .tx {
    color: var(--tx);
    text-align: right;
  }
  .empty {
    color: var(--text-dim);
    text-align: center;
    padding: 24px;
  }
</style>
