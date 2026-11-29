<script lang="ts">
  import { onMount } from "svelte";
  import { initIpc, pause, resume } from "./lib/ipc";
  import { netstate, applyTheme } from "./lib/store.svelte";
  import { formatSpeed } from "./lib/format";
  import Dashboard from "./components/Dashboard.svelte";
  import ConnectionsView from "./components/ConnectionsView.svelte";
  import HistoryView from "./components/HistoryView.svelte";
  import SettingsView from "./components/SettingsView.svelte";

  onMount(() => initIpc());

  const fmt = (v: number) => formatSpeed(v, netstate.unitsBits);

  const tabs = [
    { id: "dashboard", label: "Dashboard", phase: 0 },
    { id: "connections", label: "Connections", phase: 3 },
    { id: "history", label: "History", phase: 2 },
    { id: "settings", label: "Settings", phase: 4 },
  ] as const;
</script>

<div class="shell">
  <header class="topbar card">
    <div class="brand">
      <span class="logo" aria-hidden="true"></span>
      <span class="name">NetPulse</span>
      <span class="live" class:off={!netstate.connected}>
        {netstate.connected ? "LIVE" : "OFFLINE"}
      </span>
    </div>
    <div class="totals">
      <span class="rx">▼ {netstate.snapshot ? fmt(netstate.snapshot.rx_bps_total) : "—"}</span>
      <span class="tx">▲ {netstate.snapshot ? fmt(netstate.snapshot.tx_bps_total) : "—"}</span>
    </div>
    <div class="actions">
      <button onclick={() => (netstate.paused ? resume() : pause())}>
        {netstate.paused ? "▶ Resume" : "⏸ Pause"}
      </button>
      <button
        title="Toggle theme"
        onclick={() => applyTheme(netstate.theme === "dark" ? "light" : "dark")}
      >
        {netstate.theme === "dark" ? "☀" : "☾"}
      </button>
    </div>
  </header>

  {#if !netstate.connected}
    <div class="banner">
      Daemon not connected — retrying every 2 s. Start it with
      <code>netpulse-daemon --socket /tmp/netpulse-dev.sock</code>
    </div>
  {/if}

  <nav class="tabs">
    {#each tabs as t}
      <button
        class:active={netstate.tab === t.id}
        onclick={() => (netstate.tab = t.id)}
      >
        {t.label}
      </button>
    {/each}
  </nav>

  <main class="content">
    {#if netstate.tab === "dashboard"}
      <Dashboard />
    {:else if netstate.tab === "connections"}
      <ConnectionsView />
    {:else if netstate.tab === "history"}
      <HistoryView />
    {:else}
      <SettingsView />
    {/if}
  </main>
</div>

<style>
  .shell {
    height: 100%;
    display: flex;
    flex-direction: column;
    padding: 14px;
    gap: 10px;
  }
  .topbar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 10px 16px;
    gap: 16px;
  }
  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    font-weight: 700;
    font-size: 16px;
  }
  .logo {
    width: 22px;
    height: 22px;
    border-radius: 7px;
    background: var(--accent-grad);
    box-shadow: var(--glow);
  }
  .live {
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.1em;
    color: var(--ok);
    border: 1px solid currentColor;
    border-radius: 6px;
    padding: 2px 6px;
  }
  .live.off {
    color: var(--danger);
    animation: blink 1.2s infinite;
  }
  @keyframes blink {
    50% {
      opacity: 0.4;
    }
  }
  .totals {
    display: flex;
    gap: 18px;
    font-variant-numeric: tabular-nums;
    font-weight: 600;
  }
  .totals .rx {
    color: var(--rx);
  }
  .totals .tx {
    color: var(--tx);
  }
  .actions {
    display: flex;
    gap: 8px;
  }
  .banner {
    background: rgba(248, 113, 113, 0.12);
    border: 1px solid var(--danger);
    color: var(--text);
    border-radius: 10px;
    padding: 8px 14px;
    font-size: 13px;
  }
  .banner code {
    color: var(--accent);
  }
  .tabs {
    display: flex;
    gap: 6px;
  }
  .tabs button {
    border-radius: 999px;
    padding: 6px 16px;
    background: transparent;
  }
  .tabs button.active {
    background: var(--accent-grad);
    color: #0b0e14;
    font-weight: 600;
    border: none;
  }
  .content {
    flex: 1;
    overflow: auto;
    min-height: 0;
  }
</style>
