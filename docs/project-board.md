# NetPulse project board

Local Linux bandwidth dashboard for per-process and per-interface traffic rates.

## Workflow

```mermaid
flowchart LR
    A["Read local counters"] --> B["Attribute by process or interface"] --> C["Aggregate rates"] --> D["Show history and alerts"]
```

Read local counters → Attribute by process or interface → Aggregate rates → Show history and alerts.

## Kanban snapshot

Updated December 10, 2026. Review links show live status. Suggested work represents priorities for consideration.

| Available on main | In review | Suggested next |
| --- | --- | --- |
| [Dashboard and collection walkthrough](../README.md#how-it-works) | [Fresh-clone, sudo-free demo](https://github.com/hassanraza-ai/netpulse/pull/3) | Verify that synthetic traffic appears in the dashboard and that the demo database is separate from live data. |

## Project links

[Linux install](../README.md#install-on-linux) · [Troubleshooting](../README.md#troubleshooting)
