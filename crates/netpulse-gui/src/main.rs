//! NetPulse GUI entry point (egui). Socket path: --socket / $NETPULSE_SOCKET
//! / /run/netpulse/daemon.sock.

mod app;
mod client;

use std::path::PathBuf;

fn main() -> eframe::Result {
    let socket_path = std::env::args()
        .nth(1)
        .filter(|a| a.starts_with("--socket="))
        .map(|a| a.trim_start_matches("--socket=").to_string())
        .or_else(|| std::env::var("NETPULSE_SOCKET").ok())
        .unwrap_or_else(|| "/run/netpulse/daemon.sock".to_string());

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1160.0, 760.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title("NetPulse"),
        ..Default::default()
    };

    eframe::run_native(
        "NetPulse",
        options,
        Box::new(move |cc| {
            let (client, events, events_tx) =
                client::spawn(PathBuf::from(socket_path.clone()));
            let app = app::NetPulseApp::new(cc, socket_path.into(), client, events, events_tx);
            Ok(Box::new(app))
        }),
    )
}
