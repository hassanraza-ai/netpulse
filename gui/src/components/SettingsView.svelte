<script lang="ts">
  import { onMount } from "svelte";
  import { netstate, applyTheme } from "../lib/store.svelte";
  import { isEnabled, enable, disable } from "@tauri-apps/plugin-autostart";
  import {
    getSettings,
    setMonthlyQuota,
    setAppCap,
    setSpikeThresholds,
    setRetention,
    requestNotificationPermission,
  } from "../lib/ipc";

  let quota = $state("");
  let spikeSpeed = $state("");
  let spikeVolume = $state("");
  let retention = $state("");
  let saved = $state("");
  let newCapName = $state("");
  let newCapGb = $state("");

  function flash(msg: string) {
    saved = msg;
    setTimeout(() => (saved = ""), 3000);
  }

  async function saveQuota() {
    const gb = parseFloat(quota);
    if (Number.isNaN(gb) || gb < 0) return flash("invalid quota");
    await setMonthlyQuota(gb);
    flash(gb > 0 ? `monthly quota ${gb} GB` : "quota disabled");
  }

  async function saveCap() {
    const name = newCapName.trim();
    const gb = parseFloat(newCapGb);
    if (!name || Number.isNaN(gb)) return flash("invalid cap");
    await setAppCap(name, gb);
    newCapName = "";
    newCapGb = "";
    flash(gb > 0 ? `cap added for ${name}` : `cap removed for ${name}`);
  }

  async function removeCap(name: string) {
    await setAppCap(name, 0);
    flash(`cap removed for ${name}`);
  }

  async function saveSpike() {
    const speed = parseFloat(spikeSpeed);
    const volume = parseFloat(spikeVolume);
    await setSpikeThresholds(Number.isNaN(speed) ? 0 : speed, Number.isNaN(volume) ? 0 : volume);
    flash("spike thresholds saved");
  }

  async function saveRetention() {
    const days = parseInt(retention, 10);
    if (Number.isNaN(days)) return flash("invalid retention");
    await setRetention(days);
    flash(`retention: ${days} days`);
  }

  // Autostart: GUI opens hidden at login (daemon is a system service).
  let auto = $state(false);
  onMount(async () => {
    try {
      auto = await isEnabled();
    } catch {
      auto = false;
    }
  });
  async function toggleAutostart() {
    if (auto) await disable();
    else await enable();
    auto = !auto;
    flash(auto ? "autostart enabled" : "autostart disabled");
  }

  // Load current settings on mount and whenever the daemon refreshes them.
  $effect(() => {
    void netstate.settings; // track for reactive re-render of lists
  });

  $effect(() => {
    if (netstate.settings && quota === "") {
      quota = netstate.settings.monthly_quota_gb?.toString() ?? "";
      spikeSpeed = netstate.settings.spike_speed_mbps?.toString() ?? "";
      spikeVolume = netstate.settings.spike_window_mb?.toString() ?? "";
      retention = netstate.settings.retention_days.toString();
    }
  });

  getSettings();
</script>

<div class="wrap">
  {#if saved}<div class="banner">{saved}</div>{/if}

  <div class="card box">
    <h2>Monthly quota</h2>
    <p class="dim">System-wide budget. Alerts fire at 80 / 95 / 100 %.</p>
    <div class="row">
      <input type="number" min="0" step="1" placeholder="GB (0 = off)" bind:value={quota} />
      <button onclick={saveQuota}>save</button>
    </div>
  </div>

  <div class="card box">
    <h2>Per-app daily caps</h2>
    <p class="dim">Cap a noisy app per day, by process name.</p>
    <div class="caps">
      {#each netstate.settings?.app_caps ?? [] as [name, gb] ([name])}
        <div class="caprow">
          <span class="capname">{name}</span>
          <span class="capgb">{gb} GB/day</span>
          <button class="tiny danger" onclick={() => removeCap(name)}>remove</button>
        </div>
      {:else}
        <div class="dim none">no caps configured</div>
      {/each}
    </div>
    <div class="row">
      <input placeholder="process name (e.g. qbittorrent)" bind:value={newCapName} />
      <input type="number" min="0" step="0.5" placeholder="GB/day" bind:value={newCapGb} />
      <button onclick={saveCap}>save</button>
    </div>
  </div>

  <div class="card box">
    <h2>Spike alerts</h2>
    <p class="dim">Notify when a process sustains a speed or moves a volume within 5 minutes (0 = off).</p>
    <div class="row">
      <input type="number" min="0" step="1" placeholder="MB/s" bind:value={spikeSpeed} />
      <input type="number" min="0" step="10" placeholder="MB / 5 min" bind:value={spikeVolume} />
      <button onclick={saveSpike}>save</button>
    </div>
  </div>

  <div class="card box">
    <h2>Storage & appearance</h2>
    <div class="row">
      <span class="dim">History retention</span>
      <input type="number" min="1" max="3650" placeholder="days" bind:value={retention} />
      <button onclick={saveRetention}>save</button>
    </div>
    <div class="row">
      <span class="dim">Speed units</span>
      <button onclick={() => (netstate.unitsBits = !netstate.unitsBits)}>
        {netstate.unitsBits ? "bits/s" : "bytes/s"}
      </button>
      <span class="dim">Theme</span>
      <button onclick={() => applyTheme(netstate.theme === "dark" ? "light" : "dark")}>
        {netstate.theme === "dark" ? "dark" : "light"}
      </button>
    </div>
    <div class="row">
      <span class="dim">Desktop notifications</span>
      <button onclick={requestNotificationPermission}>enable</button>
    </div>
    <div class="row">
      <span class="dim">Start at login (hidden to tray)</span>
      <button onclick={toggleAutostart}>{auto ? "on" : "off"}</button>
    </div>
  </div>
</div>

<style>
  .wrap {
    max-width: 640px;
    margin: 0 auto;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }
  .banner {
    background: rgba(52, 211, 153, 0.12);
    border: 1px solid var(--ok);
    border-radius: 8px;
    padding: 6px 12px;
    font-size: 13px;
  }
  .box {
    padding: 16px 18px;
  }
  h2 {
    margin: 0 0 4px;
    font-size: 15px;
  }
  .dim {
    color: var(--text-dim);
    font-size: 12px;
  }
  .row {
    display: flex;
    gap: 8px;
    align-items: center;
    margin-top: 10px;
    flex-wrap: wrap;
  }
  .row input {
    background: var(--card);
    border: 1px solid var(--border);
    color: var(--text);
    border-radius: 8px;
    padding: 6px 10px;
    width: 180px;
  }
  .row .dim:first-child {
    width: 130px;
  }
  .caps {
    margin-top: 8px;
  }
  .caprow {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 4px 0;
    font-variant-numeric: tabular-nums;
  }
  .capname {
    font-weight: 600;
    flex: 1;
  }
  .capgb {
    color: var(--text-dim);
  }
  .tiny {
    font-size: 11px;
    padding: 2px 8px;
  }
  .danger {
    color: var(--danger);
    border-color: var(--danger);
  }
  .none {
    padding: 6px 0;
  }
</style>
