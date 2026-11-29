//! NetPulse egui application: dashboard, connections, history, settings.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use egui_plot::{Legend, Line, Plot, PlotPoints};

use netpulse_common::format::{format_bytes, format_speed};
use netpulse_common::protocol::{
    Alert, AlertSettings, Command, ConnectionInfo, Granularity, HistoryData, Snapshot,
};

use crate::client::{self, ClientHandle, UiEvent};

const CHART_POINTS: usize = 120;
const RX: egui::Color32 = egui::Color32::from_rgb(0x22, 0xd3, 0xee);
const TX: egui::Color32 = egui::Color32::from_rgb(0xa7, 0x8b, 0xfa);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(0x22, 0xd3, 0xee);
const DANGER: egui::Color32 = egui::Color32::from_rgb(0xf8, 0x71, 0x71);
const OK: egui::Color32 = egui::Color32::from_rgb(0x34, 0xd3, 0x99);

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Dashboard,
    Connections,
    History,
    Settings,
}

#[derive(Clone)]
enum Confirm {
    Kill { pid: u32, name: String, force: bool },
    CloseSockets { pid: u32, name: String },
}

pub struct NetPulseApp {
    client: ClientHandle,
    events: std::sync::mpsc::Receiver<UiEvent>,
    events_tx: std::sync::mpsc::Sender<UiEvent>,
    socket_path: PathBuf,

    connected: bool,
    paused: bool,
    snapshot: Option<Snapshot>,
    connections: Vec<ConnectionInfo>,
    settings: Option<AlertSettings>,
    history: Option<HistoryData>,
    alerts: Vec<Alert>,
    toast: Option<(String, Instant)>,

    chart: VecDeque<(f64, f64, f64)>, // ts_s, rx_bps, tx_bps

    tab: Tab,
    units_bits: bool,
    theme_dark: bool,

    conn_filter: String,
    resolved: HashMap<String, String>,
    hist_gran: Granularity,
    hist_range_days: u32,
    hist_loading: bool,
    picked_pid: Option<u32>,
    quota_s: String,
    spike_speed_s: String,
    spike_volume_s: String,
    retention_s: String,
    cap_name_s: String,
    cap_gb_s: String,
    confirm: Option<Confirm>,
}

impl NetPulseApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        socket_path: PathBuf,
        client: ClientHandle,
        events: std::sync::mpsc::Receiver<UiEvent>,
        events_tx: std::sync::mpsc::Sender<UiEvent>,
    ) -> Self {
        set_theme(&cc.egui_ctx, true);
        let app = Self {
            client,
            events,
            events_tx,
            socket_path,
            connected: false,
            paused: false,
            snapshot: None,
            connections: Vec::new(),
            settings: None,
            history: None,
            alerts: Vec::new(),
            toast: None,
            chart: VecDeque::with_capacity(CHART_POINTS),
            tab: Tab::Dashboard,
            units_bits: false,
            theme_dark: true,
            conn_filter: String::new(),
            resolved: HashMap::new(),
            hist_gran: Granularity::Day,
            hist_range_days: 7,
            hist_loading: false,
            picked_pid: None,
            quota_s: String::new(),
            spike_speed_s: String::new(),
            spike_volume_s: String::new(),
            retention_s: String::new(),
            cap_name_s: String::new(),
            cap_gb_s: String::new(),
            confirm: None,
        };
        app
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                UiEvent::Connected(c) => {
                    if self.connected != c {
                        self.toast = Some((
                            if c {
                                "Connected to daemon".into()
                            } else {
                                format!(
                                    "Daemon not connected — retrying… ({})",
                                    self.socket_path.display()
                                )
                            },
                            Instant::now(),
                        ));
                    }
                    self.connected = c;
                }
                UiEvent::Paused(p) => self.paused = p,
                UiEvent::Snapshot(s) => {
                    self.chart
                        .push_back((s.ts_ms as f64 / 1000.0, s.rx_bps_total, s.tx_bps_total));
                    while self.chart.len() > CHART_POINTS {
                        self.chart.pop_front();
                    }
                    self.snapshot = Some(s);
                }
                UiEvent::Connections(c) => self.connections = c,
                UiEvent::Settings(s) => {
                    if self.quota_s.is_empty() {
                        self.quota_s =
                            s.monthly_quota_gb.map(|v| v.to_string()).unwrap_or_default();
                    }
                    if self.spike_speed_s.is_empty() {
                        self.spike_speed_s =
                            s.spike_speed_mbps.map(|v| v.to_string()).unwrap_or_default();
                    }
                    if self.spike_volume_s.is_empty() {
                        self.spike_volume_s =
                            s.spike_window_mb.map(|v| v.to_string()).unwrap_or_default();
                    }
                    if self.retention_s.is_empty() {
                        self.retention_s = s.retention_days.to_string();
                    }
                    self.settings = Some(s);
                }
                UiEvent::History(h) => {
                    self.history = Some(h);
                    self.hist_loading = false;
                }
                UiEvent::Alert(a) => {
                    self.alerts.insert(0, a);
                    self.alerts.truncate(50);
                    self.toast = Some((self.alerts[0].message.clone(), Instant::now()));
                }
                UiEvent::Reply(m) => self.toast = Some((m, Instant::now())),
                UiEvent::Resolved(ip, name) => {
                    self.resolved.insert(ip, name.unwrap_or_default());
                }
            }
        }
        if let Some((_, t)) = &self.toast {
            if t.elapsed() > Duration::from_secs(4) {
                self.toast = None;
            }
        }
    }

    fn cmd(&self, cmd: Command) {
        let _ = self.client.cmd_tx.send(cmd);
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn fmt_speed(&self, bps: f64) -> String {
        format_speed(bps, self.units_bits)
    }

    fn fetch_history(&mut self) {
        let until = now_ms();
        let since = until - (self.hist_range_days as u64) * 86_400_000;
        self.hist_loading = true;
        self.cmd(Command::QueryHistory(netpulse_common::protocol::HistoryQuery {
            since_ts_ms: since,
            until_ts_ms: until,
            granularity: self.hist_gran,
        }));
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn set_theme(ctx: &egui::Context, dark: bool) {
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::same(6);
    visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(6);
    visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(6);
    ctx.set_visuals(visuals);
}

impl eframe::App for NetPulseApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events();
        ctx.request_repaint_after(Duration::from_millis(400));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        egui::Panel::top("topbar").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("NetPulse").strong().size(16.0));
                let live = if self.connected { "LIVE" } else { "OFFLINE" };
                ui.colored_label(
                    if self.connected { OK } else { DANGER },
                    egui::RichText::new(live).small().strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(s) = &self.snapshot {
                        ui.colored_label(RX, format!("↓ {}", self.fmt_speed(s.rx_bps_total)));
                        ui.colored_label(TX, format!("↑ {}", self.fmt_speed(s.tx_bps_total)));
                    } else {
                        ui.weak("— / —");
                    }
                    let pause_label = if self.paused { "resume" } else { "pause" };
                    if ui.button(pause_label).clicked() {
                        self.cmd(Command::SetPaused(!self.paused));
                    }
                    if ui.button(if self.theme_dark { "light" } else { "dark" }).clicked() {
                        self.theme_dark = !self.theme_dark;
                        set_theme(ui.ctx(), self.theme_dark);
                    }
                });
            });
            ui.add_space(4.0);
        });

        egui::Panel::top("tabs").show(ui, |ui| {
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (Tab::Dashboard, "Dashboard"),
                    (Tab::Connections, "Connections"),
                    (Tab::History, "History"),
                    (Tab::Settings, "Settings"),
                ] {
                    if ui.selectable_label(self.tab == tab, label).clicked() {
                        self.tab = tab;
                        if tab == Tab::Settings {
                            self.cmd(Command::GetSettings);
                        }
                        if tab == Tab::History && self.history.is_none() {
                            self.fetch_history();
                        }
                    }
                }
            });
            ui.add_space(2.0);
        });

        if let Some((msg, _)) = &self.toast.clone() {
            egui::Panel::top("toast").show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.colored_label(ACCENT, egui::RichText::new(msg).small());
                });
            });
        }

        match self.tab {
            Tab::Dashboard => self.view_dashboard(ui),
            Tab::Connections => self.view_connections(ui),
            Tab::History => self.view_history(ui),
            Tab::Settings => self.view_settings(ui),
        }

        self.render_confirm(&ctx);
    }
}

// ---------------------------------------------------------------- dashboard

impl NetPulseApp {
    fn view_dashboard(&mut self, ui: &mut egui::Ui) {
        let (rx, tx, peak) = {
            let mut peak = 0.0f64;
            for (_, r, t) in &self.chart {
                peak = peak.max(*r).max(*t);
            }
            (
                self.snapshot.as_ref().map(|s| s.rx_bps_total),
                self.snapshot.as_ref().map(|s| s.tx_bps_total),
                peak,
            )
        };

        ui.horizontal(|ui| {
            stat_card(ui, "▼ Download", &rx.map(|v| self.fmt_speed(v)).unwrap_or_else(|| "—".into()), RX);
            stat_card(ui, "▲ Upload", &tx.map(|v| self.fmt_speed(v)).unwrap_or_else(|| "—".into()), TX);
            stat_card(ui, "Peak (2 min)", &self.fmt_speed(peak), ACCENT);
            stat_card(
                ui,
                "This month",
                &self
                    .history
                    .as_ref()
                    .map(|_| "see History".to_string())
                    .unwrap_or_else(|| "—".into()),
                egui::Color32::GRAY,
            );
        });
        ui.add_space(6.0);

        // Live chart
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_height(190.0);
            let xs: Vec<f64> = self.chart.iter().map(|(t, _, _)| *t).collect();
            let rx_line: PlotPoints = self
                .chart
                .iter()
                .map(|(t, r, _)| [*t, *r])
                .collect::<Vec<_>>()
                .into();
            let tx_line: PlotPoints = self
                .chart
                .iter()
                .map(|(t, _, x)| [*t, *x])
                .collect::<Vec<_>>()
                .into();
            Plot::new("live")
                .legend(Legend::default())
                .height(180.0)
                .x_axis_formatter(|mark, _range| chronoish(mark.value as i64))
                .y_axis_formatter(|mark, _range| format_bytes(mark.value as u64))
                .show(ui, |plot_ui| {
                    plot_ui.line(Line::new("rx", rx_line).color(RX).width(2.0));
                    plot_ui.line(Line::new("tx", tx_line).color(TX).width(2.0));
                });
            let _ = xs.len();
        });
        ui.add_space(6.0);

        // Process list
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_height(160.0);
            ui.horizontal(|ui| {
                ui.strong("Processes");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(format!(
                        "{} active — use the menu button for actions",
                        self.snapshot.as_ref().map(|s| s.processes.len()).unwrap_or(0)
                    ));
                });
            });
            let Some(snap) = self.snapshot.clone() else {
                ui.weak(if self.connected {
                    "No traffic yet — waiting for samples…"
                } else {
                    "Waiting for daemon…"
                });
                return;
            };
            let max_rate = snap
                .processes
                .iter()
                .map(|p| p.rx_bps + p.tx_bps)
                .fold(1.0f64, f64::max);
            egui::Grid::new("procs")
                .striped(true)
                .num_columns(6)
                .spacing([12.0, 3.0])
                .min_col_width(60.0)
                .show(ui, |ui| {
                    for p in &snap.processes {
                        let total = p.rx_bps + p.tx_bps;
                        ui.allocate_ui_with_layout(
                            egui::vec2(ui.available_width() * 0.34, 18.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                bar(ui, total / max_rate, ACCENT);
                                ui.strong(&p.name);
                                ui.weak(format!("#{}", p.pid));
                            },
                        );
                        ui.colored_label(RX, format!("↓ {}", self.fmt_speed(p.rx_bps)));
                        ui.colored_label(TX, format!("↑ {}", self.fmt_speed(p.tx_bps)));
                        ui.weak(format!(
                            "total {}",
                            format_bytes(p.rx_bytes_total + p.tx_bytes_total)
                        ));
                        if ui.small_button("actions").clicked() {
                            // toggle menu via confirm-free dropdown: direct actions
                            self.confirm = Some(Confirm::Kill {
                                pid: p.pid,
                                name: p.name.clone(),
                                force: false,
                            });
                        }
                        ui.end_row();
                    }
                });
        });
    }
}

fn chronoish(secs: i64) -> String {
    let secs_of_day = secs.rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        secs_of_day / 3600,
        (secs_of_day % 3600) / 60,
        secs_of_day % 60
    )
}

/// Paint a proportional bar and reserve its space.
fn bar(ui: &mut egui::Ui, frac: f64, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(64.0, 8.0), egui::Sense::hover());
    ui.painter().rect_filled(
        rect,
        4.0,
        egui::Color32::from_gray(if ui.visuals().dark_mode { 40 } else { 220 }),
    );
    let w = rect.width() * frac.clamp(0.02, 1.0) as f32;
    if w > 1.0 {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.left_top(), egui::vec2(w, rect.height())),
            4.0,
            color.gamma_multiply(0.55),
        );
    }
}

fn stat_card(ui: &mut egui::Ui, label: &str, value: &str, color: egui::Color32) {
    egui::Frame::group(ui.style())
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_min_width(150.0);
            ui.label(egui::RichText::new(label).small().color(egui::Color32::GRAY));
            ui.label(egui::RichText::new(value).strong().size(20.0).color(color));
        });
}

// ------------------------------------------------------------- connections

impl NetPulseApp {
    fn view_connections(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Connections");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak(format!(
                    "{} sockets · resolve is on-demand",
                    self.connections.len()
                ));
                ui.add(
                    egui::TextEdit::singleline(&mut self.conn_filter)
                        .hint_text("filter: name / ip / port / state")
                        .desired_width(240.0),
                );
            });
        });
        ui.add_space(4.0);

        let f = self.conn_filter.to_lowercase();
        let rows: Vec<ConnectionInfo> = self
            .connections
            .iter()
            .filter(|c| {
                if f.is_empty() {
                    true
                } else {
                    c.name.to_lowercase().contains(&f)
                        || c.raddr.contains(&self.conn_filter)
                        || c.lport.to_string() == self.conn_filter
                        || c.state.to_lowercase() == f
                }
            })
            .cloned()
            .collect();

        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("conns")
                .striped(true)
                .num_columns(5)
                .spacing([12.0, 3.0])
                .min_col_width(70.0)
                .show(ui, |ui| {
                    ui.weak("process");
                    ui.weak("proto");
                    ui.weak("state");
                    ui.weak("remote");
                    ui.weak("");
                    ui.end_row();
                    for c in &rows {
                        ui.horizontal(|ui| {
                            ui.strong(&c.name);
                            ui.weak(format!("#{}", c.pid));
                        });
                        ui.weak(format!("{}/{}", c.proto, if c.family == "ipv4" { "4" } else { "6" }));
                        ui.colored_label(ACCENT, &c.state);
                        ui.horizontal(|ui| {
                            let shown = self
                                .resolved
                                .get(&c.raddr)
                                .filter(|s| !s.is_empty())
                                .cloned()
                                .unwrap_or_else(|| c.raddr.clone());
                            ui.monospace(format!("{shown}:{}", c.rport));
                            if ui.small_button("dns").clicked() {
                                client::resolve_async(&self.events_tx.clone(), c.raddr.clone());
                            }
                        });
                        if c.proto == "tcp" && c.state != "LISTEN" {
                            if ui
                                .small_button("close")
                                .on_hover_text("SOCK_DESTROY these sockets")
                                .clicked()
                            {
                                self.confirm = Some(Confirm::CloseSockets {
                                    pid: c.pid,
                                    name: c.name.clone(),
                                });
                            }
                        } else {
                            ui.weak("");
                        }
                        ui.end_row();
                    }
                    if rows.is_empty() {
                        ui.weak(if self.connected {
                            "No sockets — open a web page."
                        } else {
                            "Waiting for daemon…"
                        });
                        ui.end_row();
                    }
                });
        });
    }
}

// ----------------------------------------------------------------- history

impl NetPulseApp {
    fn view_history(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("History");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("export CSV").clicked() {
                    self.export_csv();
                }
                if ui
                    .button(if self.hist_loading { "…" } else { "refresh" })
                    .clicked()
                {
                    self.fetch_history();
                }
                let ranges = [(1u32, "24 h"), (7, "7 days"), (30, "30 days"), (90, "90 days")];
                for (days, label) in ranges {
                    if ui.selectable_label(self.hist_range_days == days, label).clicked() {
                        self.hist_range_days = days;
                        self.fetch_history();
                    }
                }
                for (g, label) in [
                    (Granularity::Hour, "hourly"),
                    (Granularity::Day, "daily"),
                    (Granularity::Month, "monthly"),
                ] {
                    if ui.selectable_label(self.hist_gran == g, label).clicked() {
                        self.hist_gran = g;
                        self.fetch_history();
                    }
                }
            });
        });
        ui.add_space(4.0);

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_height(230.0);
            if let Some(d) = self.history.clone() {
                let pts_rx: PlotPoints = d
                    .series
                    .iter()
                    .map(|s| [(s.ts_ms / 1000) as f64, s.rx as f64])
                    .collect::<Vec<_>>()
                    .into();
                let pts_tx: PlotPoints = d
                    .series
                    .iter()
                    .map(|s| [(s.ts_ms / 1000) as f64, s.tx as f64])
                    .collect::<Vec<_>>()
                    .into();
                Plot::new("history")
                    .legend(Legend::default())
                    .height(210.0)
                    .x_axis_formatter(|mark, _range| {
                        let secs = mark.value as i64;
                        match self.hist_gran {
                            Granularity::Hour | Granularity::Minute => {
                                let sod = secs.rem_euclid(86_400);
                                format!("{:02}:{:02}", sod / 3600, (sod % 3600) / 60)
                            }
                            Granularity::Day => {
                                let (y, m, day) = civil_date(secs);
                                format!("{day}/{m} ({})", month_short(m, y))
                            }
                            Granularity::Month => {
                                let (y, m, _d) = civil_date(secs);
                                format!("{m}/{}", y)
                            }
                        }
                    })
                    .y_axis_formatter(|mark, _range| format_bytes(mark.value as u64))
                    .show(ui, |plot_ui| {
                        plot_ui.line(Line::new("rx", pts_rx).color(RX).width(2.0));
                        plot_ui.line(Line::new("tx", pts_tx).color(TX).width(2.0));
                    });
            } else {
                ui.weak("No data yet — refresh after the daemon has stored rollups.");
            }
        });
        ui.add_space(6.0);

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_min_height(120.0);
            ui.horizontal(|ui| {
                ui.strong("Per-process usage");
                if self.picked_pid.is_some() {
                    if ui.small_button("show all").clicked() {
                        self.picked_pid = None;
                    }
                } else {
                    ui.weak("(top processes — click a row to filter)");
                }
            });
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("histprocs")
                    .striped(true)
                    .num_columns(4)
                    .spacing([12.0, 3.0])
                    .show(ui, |ui| {
                        if let Some(d) = self.history.clone() {
                            for r in &d.per_process {
                                if self.picked_pid.is_some() && self.picked_pid != Some(r.pid) {
                                    continue;
                                }
                                let when = egui::RichText::new(bucket_label(r.ts_ms, self.hist_gran))
                                    .small()
                                    .color(egui::Color32::GRAY);
                                if ui.selectable_label(self.picked_pid == Some(r.pid), when).clicked() {
                                    self.picked_pid =
                                        if self.picked_pid == Some(r.pid) { None } else { Some(r.pid) };
                                }
                                ui.strong(&r.name);
                                ui.colored_label(RX, format!("↓ {}", format_bytes(r.rx)));
                                ui.colored_label(TX, format!("↑ {}", format_bytes(r.tx)));
                                ui.end_row();
                            }
                            if d.per_process.is_empty() {
                                ui.weak("No data in range.");
                                ui.end_row();
                            }
                        }
                    });
            });
        });
    }

    fn export_csv(&mut self) {
        let Some(d) = &self.history else {
            return;
        };
        let mut lines = vec!["timestamp,rx_bytes,tx_bytes".to_string()];
        for s in &d.series {
            lines.push(format!(
                "{},{},{}",
                iso_utc(s.ts_ms),
                s.rx,
                s.tx
            ));
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        let path = format!(
            "{home}/netpulse-export-{:?}-{}d.csv",
            self.hist_gran, self.hist_range_days
        );
        match std::fs::write(&path, lines.join("\n")) {
            Ok(()) => self.toast(format!("CSV written to {path}")),
            Err(e) => self.toast(format!("CSV write failed: {e}")),
        }
    }
}

fn bucket_label(ts_ms: u64, gran: Granularity) -> String {
    let secs = (ts_ms / 1000) as i64;
    match gran {
        Granularity::Hour | Granularity::Minute => {
            let sod = secs.rem_euclid(86_400);
            format!(
                "{:02}:{:02}",
                sod / 3600,
                (sod % 3600) / 60
            )
        }
        Granularity::Day => {
            let (y, m, d) = civil_date(secs);
            format!("{d}/{m} ({})", month_short(m, y))
        }
        Granularity::Month => {
            let (y, m, _) = civil_date(secs);
            format!("{}/{}", m, y)
        }
    }
}

fn month_short(m: i64, _y: i64) -> &'static str {
    const NAMES: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    NAMES.get((m.max(1) - 1) as usize).copied().unwrap_or("?")
}

/// (year, month, day) from epoch seconds — civil-from-days, UTC.
fn civil_date(secs: i64) -> (i64, i64, i64) {
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

fn iso_utc(ts_ms: u64) -> String {
    let secs = (ts_ms / 1000) as i64;
    let (y, m, d) = civil_date(secs);
    let sod = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

// ---------------------------------------------------------------- settings

impl NetPulseApp {
    fn view_settings(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Settings");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("reload").clicked() {
                    self.cmd(Command::GetSettings);
                }
            });
        });
        ui.add_space(6.0);

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.strong("Monthly quota");
            ui.weak("System-wide budget; alerts at 80 / 95 / 100 %.");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.quota_s)
                        .hint_text("GB (empty = off)")
                        .desired_width(140.0),
                );
                if ui.button("save").clicked() {
                    let gb = self.quota_s.trim().parse::<f64>().unwrap_or(0.0);
                    self.cmd(Command::SetMonthlyQuota { gb });
                    self.toast("quota saved");
                }
            });
        });
        ui.add_space(6.0);

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.strong("Per-app daily caps");
            if let Some(s) = &self.settings {
                if s.app_caps.is_empty() {
                    ui.weak("no caps configured");
                }
                for (name, gb) in &s.app_caps {
                    ui.horizontal(|ui| {
                        ui.strong(name);
                        ui.weak(format!("{gb} GB/day"));
                        if ui.small_button("remove").clicked() {
                            self.cmd(Command::SetAppCap { name: name.clone(), daily_gb: 0.0 });
                        }
                    });
                }
            } else {
                ui.weak("loading…");
            }
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.cap_name_s)
                        .hint_text("process name")
                        .desired_width(160.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.cap_gb_s)
                        .hint_text("GB/day")
                        .desired_width(80.0),
                );
                if ui.button("save").clicked() {
                    let name = self.cap_name_s.trim().to_string();
                    let gb = self.cap_gb_s.trim().parse::<f64>().unwrap_or(0.0);
                    if !name.is_empty() {
                        self.cmd(Command::SetAppCap { name, daily_gb: gb });
                        self.toast("cap saved");
                    }
                }
            });
        });
        ui.add_space(6.0);

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.strong("Spike alerts");
            ui.weak("Sustained speed or 5-minute volume (0 = off).");
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.spike_speed_s)
                        .hint_text("MB/s")
                        .desired_width(90.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut self.spike_volume_s)
                        .hint_text("MB / 5 min")
                        .desired_width(110.0),
                );
                if ui.button("save").clicked() {
                    let speed = self.spike_speed_s.trim().parse::<f64>().unwrap_or(0.0);
                    let volume = self.spike_volume_s.trim().parse::<f64>().unwrap_or(0.0);
                    self.cmd(Command::SetSpikeThresholds { speed_mbps: speed, window_mb: volume });
                    self.toast("spike thresholds saved");
                }
            });
        });
        ui.add_space(6.0);

        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.strong("Storage & appearance");
            ui.horizontal(|ui| {
                ui.weak("history retention (days)");
                ui.add(
                    egui::TextEdit::singleline(&mut self.retention_s)
                        .desired_width(70.0),
                );
                if ui.button("save").clicked() {
                    if let Ok(days) = self.retention_s.trim().parse::<u32>() {
                        self.cmd(Command::SetRetention { days });
                        self.toast("retention saved");
                    }
                }
            });
            let units_bits = self.units_bits;
            let theme_dark = self.theme_dark;
            ui.horizontal(|ui| {
                ui.weak("speed units");
                if ui
                    .selectable_label(units_bits, if units_bits { "bits/s" } else { "bytes/s" })
                    .clicked()
                {
                    self.units_bits = !units_bits;
                }
                ui.weak("theme");
                if ui
                    .selectable_label(true, if theme_dark { "dark" } else { "light" })
                    .clicked()
                {
                    self.theme_dark = !theme_dark;
                    set_theme(ui.ctx(), self.theme_dark);
                }
            });
        });
    }
}

// ----------------------------------------------------------------- confirm

impl NetPulseApp {
    fn render_confirm(&mut self, ctx: &egui::Context) {
        let Some(c) = self.confirm.clone() else {
            return;
        };
        let (title, body, yes_label, danger) = match &c {
            Confirm::Kill { pid, name, force } => (
                "Kill process",
                format!("Kill {name} (pid {pid}){}", if *force { " with SIGKILL?" } else { "?" }),
                if *force { "force kill" } else { "kill" },
                true,
            ),
            Confirm::CloseSockets { pid, name } => (
                "Close connections",
                format!("Close all sockets of {name} (pid {pid})?"),
                "close them",
                false,
            ),
        };
        let mut open = true;
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(body);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("cancel").clicked() {
                        self.confirm = None;
                    }
                    let btn = egui::Button::new(
                        egui::RichText::new(yes_label).color(if danger { DANGER } else { ACCENT }),
                    );
                    if ui.add(btn).clicked() {
                        match &c {
                            Confirm::Kill { pid, force, .. } => {
                                self.cmd(Command::KillProcess { pid: *pid, force: *force });
                                self.toast("kill request sent");
                            }
                            Confirm::CloseSockets { pid, .. } => {
                                self.cmd(Command::CloseProcessSockets { pid: *pid });
                                self.toast("close-sockets request sent");
                            }
                        }
                        self.confirm = None;
                    }
                });
            });
        if !open {
            self.confirm = None;
        }
    }
}
