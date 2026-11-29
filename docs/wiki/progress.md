# Progress log

History only. One dated line per landed milestone; newest last.

- 2026-11-29 — Grilling interview complete: 21 decisions recorded (decisions.md).
- 2026-11-29 — Plan approved; development started. Workspace scaffolded (git init,
  Cargo workspace, netpulse-common protocol/format/pod with 8 passing tests,
  netpulse-daemon skeleton: Collector trait + mock + aggregator + UDS JSON-lines
  server + commands, 6 passing tests).
- 2026-11-29 — GUI scaffolded: Tauri 2 shell (link_loop + daemon_command), Svelte 5
  dashboard (stat cards, uPlot live chart, process list, tabs, dark/light themes),
  svelte-check 0 errors, vite build clean. App icon SVG + full tauri icon set.
- 2026-11-29 — Swarm mode started (chief-of-staff). Wave 1 launched: eBPF collector
  agent, persistence agent, packaging agent.
- 2026-11-29 — Desktop crashed repeatedly during heavy builds (7.2 GB RAM). Decision #22: low-end RAM budget + build discipline. Repo published: github.com/hassanraza-ai/netpulse (public). Commit 425e0d3 pushed.
- 2026-11-29 — Desktop-crash diagnosis: multiple pre-existing GUI segfaults, not OOM; user advised Xorg/memtest/GPU-accel steps.
- 2026-11-29 — Decision #23: GUI redesigned to egui/eframe. netpulse-gui rewritten (client std-threads + 4 views + confirm modals), compiles, e2e verified with mock daemon. Daemon RSS 11.6 MB. Pushed to github.com/hassanraza-ai/netpulse.
- 2026-11-29 — Real eBPF attached to enx0+eno1 (docker0 excluded). OPEN ISSUE: FLOWS map empty → GUI no data. Sampler diagnostics prepared; user must restart daemon via sudo in their own terminal (polkit dialogs broken). Full handoff in handoff.md.
