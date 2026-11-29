<script lang="ts">
  import { netstate } from "../lib/store.svelte";
  import { formatSpeed, formatBytes } from "../lib/format";
  import { killProcess, closeProcessSockets } from "../lib/ipc";

  const rows = $derived(netstate.snapshot?.processes ?? []);
  const maxRate = $derived(
    Math.max(1, ...rows.map((r) => r.rx_bps + r.tx_bps)),
  );

  let menuFor = $state<number | null>(null);
  let notice = $state("");

  function toggleMenu(pid: number) {
    menuFor = menuFor === pid ? null : pid;
  }

  async function kill(pid: number, name: string, force: boolean) {
    if (!confirm(`Kill ${name} (pid ${pid})${force ? " with SIGKILL" : ""}?`)) return;
    menuFor = null;
    await killProcess(pid, force);
    notice = `kill request sent for ${name}`;
    setTimeout(() => (notice = ""), 3500);
  }

  async function cutOff(pid: number, name: string) {
    if (!confirm(`Close all sockets of ${name} (pid ${pid})?`)) return;
    menuFor = null;
    await closeProcessSockets(pid);
    notice = `close-sockets request sent for ${name}`;
    setTimeout(() => (notice = ""), 3500);
  }
</script>

{#if notice}<div class="notice">{notice}</div>{/if}

<div class="head">
  <span class="title">Processes</span>
  <span class="hint">{rows.length} active · ⋮ = actions</span>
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
      <span class="menu">
        <button class="dots" onclick={() => toggleMenu(r.pid)}>⋮</button>
      </span>
      {#if menuFor === r.pid}
        <div class="popup">
          <button onclick={() => kill(r.pid, r.name, false)}>kill (SIGTERM)</button>
          <button class="danger" onclick={() => kill(r.pid, r.name, true)}>force kill (SIGKILL)</button>
          <button onclick={() => cutOff(r.pid, r.name)}>close its connections</button>
        </div>
      {/if}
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
    grid-template-columns: 1fr 130px 130px 110px 34px;
    align-items: center;
    gap: 10px;
    padding: 7px 10px;
    border-radius: 10px;
    position: relative;
  }
  .menu {
    text-align: right;
  }
  .dots {
    border: none;
    background: transparent;
    color: var(--text-dim);
    font-size: 16px;
    padding: 0 4px;
  }
  .popup {
    position: absolute;
    right: 8px;
    top: 30px;
    background: var(--card-solid);
    border: 1px solid var(--border);
    border-radius: 10px;
    box-shadow: var(--shadow);
    display: flex;
    flex-direction: column;
    min-width: 190px;
    z-index: 5;
    overflow: hidden;
  }
  .popup button {
    border: none;
    border-radius: 0;
    text-align: left;
    padding: 8px 14px;
    background: transparent;
  }
  .popup button:hover {
    background: rgba(127, 127, 127, 0.12);
  }
  .popup .danger {
    color: var(--danger);
  }
  .notice {
    background: rgba(34, 211, 238, 0.1);
    border: 1px solid var(--accent);
    border-radius: 8px;
    padding: 5px 12px;
    font-size: 12px;
    margin: 0 10px 6px;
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
