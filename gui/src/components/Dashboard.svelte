<script lang="ts">
  import SpeedChart from "./SpeedChart.svelte";
  import ProcessList from "./ProcessList.svelte";
  import { netstate, chart } from "../lib/store.svelte";
  import { formatSpeed, formatBytes } from "../lib/format";

  const thisMonth = { used: 0 }; // real quota wiring lands in phase 4

  function peak(): number {
    let p = 0;
    for (let i = 0; i < chart.rx.length; i++) {
      p = Math.max(p, chart.rx[i], chart.tx[i]);
    }
    return p;
  }
</script>

<div class="grid">
  <div class="card stat">
    <div class="label">▼ Download</div>
    <div class="value rx">
      {netstate.snapshot ? formatSpeed(netstate.snapshot.rx_bps_total, netstate.unitsBits) : "—"}
    </div>
  </div>
  <div class="card stat">
    <div class="label">▲ Upload</div>
    <div class="value tx">
      {netstate.snapshot ? formatSpeed(netstate.snapshot.tx_bps_total, netstate.unitsBits) : "—"}
    </div>
  </div>
  <div class="card stat">
    <div class="label">◈ Peak (2 min)</div>
    <div class="value">{formatSpeed(peak(), netstate.unitsBits)}</div>
  </div>
  <div class="card stat">
    <div class="label">▣ This month</div>
    <div class="value dim">{thisMonth.used === 0 ? "— (phase 4)" : formatBytes(thisMonth.used)}</div>
  </div>

  <div class="card chart">
    <SpeedChart />
  </div>

  <div class="card list">
    <ProcessList />
  </div>
</div>

<style>
  .grid {
    display: grid;
    grid-template-columns: repeat(4, 1fr);
    grid-template-rows: auto 1fr;
    gap: 12px;
    height: 100%;
  }
  .stat {
    padding: 14px 16px;
  }
  .label {
    color: var(--text-dim);
    font-size: 12px;
    font-weight: 600;
    letter-spacing: 0.06em;
  }
  .value {
    margin-top: 6px;
    font-size: 22px;
    font-weight: 700;
    font-variant-numeric: tabular-nums;
  }
  .value.rx {
    color: var(--rx);
  }
  .value.tx {
    color: var(--tx);
  }
  .value.dim {
    color: var(--text-dim);
    font-size: 16px;
  }
  .chart {
    grid-column: 1 / -1;
    min-height: 180px;
    padding: 10px;
  }
  .list {
    grid-column: 1 / -1;
    min-height: 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
</style>
