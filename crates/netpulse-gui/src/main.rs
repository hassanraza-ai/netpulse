//! NetPulse GUI entry point (egui). Socket path: --socket PATH / $NETPULSE_SOCKET
//! / /run/netpulse/daemon.sock.

mod app;
mod client;
mod config;

fn main() -> eframe::Result {
    let socket_path =
        match config::socket_path(std::env::args_os().skip(1), std::env::var_os("NETPULSE_SOCKET")) {
            Ok(path) => path,
            Err(error) => {
                eprintln!("NetPulse: {error}");
                std::process::exit(2);
            }
        };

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
            let (client, events, events_tx) = client::spawn(socket_path.clone());
            let app = app::NetPulseApp::new(cc, socket_path.clone(), client, events, events_tx);
            Ok(Box::new(app))
        }),
    )
}
