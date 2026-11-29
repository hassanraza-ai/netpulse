<script lang="ts">
  import { onMount, onDestroy } from "svelte";
  import uPlot from "uplot";
  import "uplot/dist/uPlot.min.css";
  import { chart, netstate } from "../lib/store.svelte";
  import { formatSpeed } from "../lib/format";

  let container: HTMLDivElement;
  let up: uPlot | null = null;
  let raf = 0;

  function data(): uPlot.AlignedData {
    return [
      chart.ts.map((t) => t / 1000),
      chart.rx.slice(),
      chart.tx.slice(),
    ];
  }

  function token(): { rx: string; tx: string; dim: string } {
    const cs = getComputedStyle(document.documentElement);
    return {
      rx: cs.getPropertyValue("--rx").trim() || "#22d3ee",
      tx: cs.getPropertyValue("--tx").trim() || "#a78bfa",
      dim: cs.getPropertyValue("--text-dim").trim() || "#8b93a7",
    };
  }

  /// Append an alpha channel to a hex color (#rrggbb → #rrggbbaa).
  function alphaHex(hex: string, a: number): string {
    if (/^#[0-9a-fA-F]{6}$/.test(hex)) {
      return `${hex}${Math.round(a * 255)
        .toString(16)
        .padStart(2, "0")}`;
    }
    return hex;
  }

  const yLabels =
    (bits: boolean) =>
    (_u: uPlot, splits: number[]): (string | number | null)[] =>
      splits.map((t) => formatSpeed(t, bits).replace(" ", ""));

  function build(): void {
    if (!container) return;
    const c = token();
    const w = container.clientWidth || 600;
    const h = container.clientHeight || 180;
    const gridStyle = { stroke: alphaHex(c.dim, 0.16), width: 1 };
    const opts: uPlot.Options = {
      width: w,
      height: h,
      cursor: { show: false },
      legend: { show: false },
      axes: [
        {
          stroke: c.dim,
          grid: gridStyle,
          ticks: { show: false },
          values: (_u, splits) =>
            splits.map((t) => {
              const d = new Date(t * 1000);
              return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}:${String(d.getSeconds()).padStart(2, "0")}`;
            }),
        },
        {
          stroke: c.dim,
          grid: gridStyle,
          ticks: { show: false },
          values: yLabels(netstate.unitsBits),
        },
      ],
      series: [
        {},
        {
          label: "rx",
          stroke: c.rx,
          fill: alphaHex(c.rx, 0.14),
          width: 2,
          points: { show: false },
          spanGaps: true,
        },
        {
          label: "tx",
          stroke: c.tx,
          fill: alphaHex(c.tx, 0.14),
          width: 2,
          points: { show: false },
          spanGaps: true,
        },
      ],
    };
    up?.destroy();
    up = new uPlot(opts, data(), container);
  }

  function poll(): void {
    if (chart.dirty && up) {
      chart.dirty = false;
      up.setData(data());
    }
    raf = requestAnimationFrame(poll);
  }

  onMount(() => {
    build();
    raf = requestAnimationFrame(poll);
    const ro = new ResizeObserver(() => {
      if (up && container) {
        up.setSize({ width: container.clientWidth, height: container.clientHeight });
      }
    });
    ro.observe(container);
    return () => ro.disconnect();
  });

  onDestroy(() => {
    cancelAnimationFrame(raf);
    up?.destroy();
  });
</script>

<div class="wrap" bind:this={container}></div>

<style>
  .wrap {
    width: 100%;
    height: 100%;
    min-height: 160px;
  }
</style>
