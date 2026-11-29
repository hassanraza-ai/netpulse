<script lang="ts">
  import { netstate } from "../lib/store.svelte";
  import { formatSpeed, formatBytes } from "../lib/format";

  const rows = $derived(netstate.snapshot?.processes ?? []);
  const maxRate = $derived(
    Math.max(1, ...rows.map((r) => r.rx_bps + r.tx_bps)),
  );
</script>

<div class="head">
  <span class="title">Processes</span>
  <span class="hint">{rows.length} active · click ⋮ for actions (phase 5)</span>
</div>

<div class="table">
  {#each rows as r (r.pid)}
    {@const total = r.rx_bps + r.tx_bps}
    <div class="row" class:idle={total < 1}>
      <div class="barcell">
        <div class="bar" style={`width:${Math.max(2, (total / maxRate) * 100)}%`}></div>
        <span class="name">{r.name}</span>
        <span class="pid">#{r.pid}</span>
      </div>
      <span class="rate rx">▼ {formatSpeed(r.rx_bps, netstate.unitsBits)}</span>
      <span class="rate tx">▲ {formatSpeed(r.tx_bps, netstate.unitsBits)}</span>
      <span class="tot">Σ {formatBytes(r.rx_bytes_total + r.tx_bytes_total)}</span>
    </div>
  {:else}
    <div class="empty">
      {netstate.connected ? "No traffic yet — waiting for samples…" : "Waiting for daemon…"}
    </div>
  {/each}
</div>

<style>
  .head {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    padding: 10px 14px 6px;
  }
  .title {
    font-weight: 700;
  }
  .hint {
    color: var(--text-dim);
    font-size: 12px;
  }
  .table {
    flex: 1;
    overflow: auto;
    padding: 0 8px 8px;
  }
  .row {
    display: grid;
    grid-template-columns: 1fr 130px 130px 110px;
    align-items: center;
    gap: 10px;
    padding: 7px 10px;
    border-radius: 10px;
    position: relative;
  }
  .row:hover {
    background: rgba(127, 127, 127, 0.08);
  }
  .row.idle {
    opacity: 0.45;
  }
  .barcell {
    position: relative;
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .bar {
    position: absolute;
    left: 0;
    top: 3px;
    bottom: 3px;
    border-radius: 6px;
    background: var(--accent-grad);
    opacity: 0.18;
  }
  .name {
    position: relative;
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .pid {
    position: relative;
    color: var(--text-dim);
    font-size: 11px;
  }
  .rate {
    font-variant-numeric: tabular-nums;
    text-align: right;
  }
  .rate.rx {
    color: var(--rx);
  }
  .rate.tx {
    color: var(--tx);
  }
  .tot {
    color: var(--text-dim);
    font-variant-numeric: tabular-nums;
    text-align: right;
  }
  .empty {
    color: var(--text-dim);
    padding: 24px;
    text-align: center;
  }
</style>
