<script lang="ts">
  import { netstate, type ConnectionInfo } from "../lib/store.svelte";
  import { closeProcessSockets, resolveHost } from "../lib/ipc";

  let filter = $state("");
  let resolved = $state<Record<string, string>>({});
  let busy = $state<number | null>(null);
  let notice = $state("");

  const rows = $derived(
    netstate.connections.filter((c) => {
      if (!filter) return true;
      const f = filter.toLowerCase();
      return (
        c.name.toLowerCase().includes(f) ||
        c.raddr.includes(filter) ||
        String(c.rport) === filter ||
        c.state.toLowerCase() === f
      );
    }),
  );

  function setHost(ip: string, host: string | null) {
    if (host) resolved = { ...resolved, [ip]: host };
  }

  async function resolveRow(r: ConnectionInfo) {
    const h = await resolveHost(r.raddr);
    setHost(r.raddr, h);
  }

  async function closeRow(r: ConnectionInfo) {
    if (!confirm(`Close ${r.proto.toUpperCase()} ${r.laddr}:${r.lport} → ${r.raddr}:${r.rport} of ${r.name}?`)) return;
    busy = r.pid;
    await closeProcessSockets(r.pid);
    busy = null;
    notice = "Close request sent — the row disappears once the socket is gone.";
    setTimeout(() => (notice = ""), 4000);
  }

  function host(r: ConnectionInfo): string {
    return resolved[r.raddr] ?? r.raddr;
  }
</script>

<div class="head">
  <span class="title">Connections</span>
  <span class="hint">{rows.length} sockets · resolve is on-demand (no bulk DNS)</span>
  <input
    class="filter"
    placeholder="filter: name / ip / port / state"
    bind:value={filter}
  />
</div>

{#if notice}<div class="banner">{notice}</div>{/if}

<div class="table">
  <div class="row header">
    <span>process</span><span>proto</span><span>state</span><span>remote</span><span></span>
  </div>
  {#each rows as r (r.inode)}
    <div class="row">
      <span class="name">{r.name} <em>#{r.pid}</em></span>
      <span class="proto">{r.proto}/{r.family === "ipv4" ? "4" : "6"}</span>
      <span class="state">{r.state}</span>
      <span class="remote">
        {host(r)}:{r.rport}
        <button class="tiny" title="Resolve hostname" onclick={() => resolveRow(r)}>dns</button>
      </span>
      <span class="actions">
        {#if r.proto === "tcp" && r.state !== "LISTEN"}
          <button class="tiny danger" disabled={busy === r.pid} onclick={() => closeRow(r)}>close</button>
        {/if}
      </span>
    </div>
  {:else}
    <div class="empty">
      {netstate.connected ? "No sockets yet — open a web page." : "Waiting for daemon…"}
    </div>
  {/each}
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
  }
  .hint {
    color: var(--text-dim);
    font-size: 12px;
    flex: 1;
  }
  .filter {
    background: var(--card);
    border: 1px solid var(--border);
    color: var(--text);
    border-radius: 8px;
    padding: 6px 10px;
    width: 240px;
  }
  .banner {
    background: rgba(52, 211, 153, 0.12);
    border: 1px solid var(--ok);
    border-radius: 8px;
    padding: 6px 12px;
    font-size: 13px;
    margin-bottom: 8px;
  }
  .table {
    flex: 1;
    overflow: auto;
  }
  .row {
    display: grid;
    grid-template-columns: 170px 56px 90px 1fr 80px;
    gap: 8px;
    padding: 6px 10px;
    border-radius: 8px;
    align-items: center;
    font-variant-numeric: tabular-nums;
  }
  .row:hover {
    background: rgba(127, 127, 127, 0.08);
  }
  .row.header {
    color: var(--text-dim);
    font-size: 12px;
    position: sticky;
    top: 0;
    background: var(--bg);
    z-index: 1;
  }
  .name {
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .name em {
    color: var(--text-dim);
    font-style: normal;
    font-size: 11px;
  }
  .proto {
    color: var(--text-dim);
    font-size: 12px;
  }
  .state {
    color: var(--accent);
    font-size: 12px;
  }
  .remote {
    font-family: ui-monospace, monospace;
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tiny {
    font-size: 11px;
    padding: 2px 8px;
    margin-left: 6px;
  }
  .danger {
    color: var(--danger);
    border-color: var(--danger);
  }
  .empty {
    color: var(--text-dim);
    text-align: center;
    padding: 24px;
  }
</style>
