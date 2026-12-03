use core::{
    bluez::{self, BtDevice},
    pipewire::{self, AudioSink},
};
use eframe::egui;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

enum UiEvent {
    DevicesLoaded(Result<Vec<BtDevice>, String>),
    ConnectionResult(Result<String, String>),
}

struct SimplifyApp {
    devices: Vec<BtDevice>,
    sinks: Vec<AudioSink>,
    selected_sinks: HashSet<String>,
    group_name: String,
    active_group: String,
    unlink_target: String,
    delays_ms: HashMap<u64, i64>,
    status_msg: String,
    last_refresh: Instant,
    rt_handle: tokio::runtime::Handle,
    tx: Sender<UiEvent>,
    rx: Receiver<UiEvent>,
}

impl SimplifyApp {
    fn new(rt_handle: tokio::runtime::Handle) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            devices: Vec::new(),
            sinks: Vec::new(),
            selected_sinks: HashSet::new(),
            group_name: "living-room".to_string(),
            active_group: "living-room".to_string(),
            unlink_target: String::new(),
            delays_ms: HashMap::new(),
            status_msg: "Ready".to_string(),
            last_refresh: Instant::now() - Duration::from_secs(10),
            rt_handle,
            tx,
            rx,
        };
        app.refresh_all();
        app
    }

    fn refresh_all(&mut self) {
        self.last_refresh = Instant::now();

        match pipewire::list_sinks() {
            Ok(sinks) => {
                for s in &sinks {
                    self.delays_ms.entry(s.id).or_insert(0);
                }
                if self.unlink_target.is_empty() {
                    if let Some(bt) = sinks.iter().find(|s| s.is_bluetooth) {
                        self.unlink_target = bt.node_name.clone();
                    }
                }
                self.sinks = sinks;
            }
            Err(e) => self.status_msg = format!("PipeWire error: {e}"),
        }

        let tx = self.tx.clone();
        self.rt_handle.spawn(async move {
            let res = bluez::list_devices().await.map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::DevicesLoaded(res));
        });
    }

    fn toggle_bt(&mut self, address: String, connect: bool) {
        let tx = self.tx.clone();
        let label = if connect { "Connecting" } else { "Disconnecting" };
        self.status_msg = format!("{label} {address}...");

        self.rt_handle.spawn(async move {
            let res = bluez::set_connection(&address, connect)
                .await
                .map(|dev| {
                    let action = if connect { "Connected" } else { "Disconnected" };
                    format!("{action} {}", dev.name)
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::ConnectionResult(res));
        });
    }

    fn poll_events(&mut self) {
        let mut needs_bt_refresh = false;
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                UiEvent::DevicesLoaded(Ok(devs)) => self.devices = devs,
                UiEvent::DevicesLoaded(Err(err)) => self.status_msg = format!("BlueZ error: {err}"),
                UiEvent::ConnectionResult(Ok(msg)) => {
                    self.status_msg = msg;
                    needs_bt_refresh = true;
                }
                UiEvent::ConnectionResult(Err(err)) => self.status_msg = format!("Error: {err}"),
            }
        }
        if needs_bt_refresh {
            self.refresh_all();
        }
        if self.last_refresh.elapsed() > Duration::from_secs(5) {
            self.refresh_all();
        }
    }
}

impl eframe::App for SimplifyApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events();

        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("simplify");
                ui.separator();
                if ui.button("Refresh").clicked() {
                    self.refresh_all();
                }
                ui.label(&self.status_msg);
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.collapsing("Bluetooth Devices", |ui| {
                    if self.devices.is_empty() {
                        ui.label("No Bluetooth devices found.");
                    }
                    for dev in self.devices.clone() {
                        ui.horizontal(|ui| {
                            ui.label(format!("{} ({})", dev.name, dev.address));
                            if dev.connected {
                                ui.colored_label(egui::Color32::LIGHT_GREEN, "Connected");
                                if ui.button("Disconnect").clicked() {
                                    self.toggle_bt(dev.address, false);
                                }
                            } else {
                                ui.weak("Disconnected");
                                if ui.button("Connect").clicked() {
                                    self.toggle_bt(dev.address, true);
                                }
                            }
                        });
                    }
                });

                ui.separator();
                ui.heading("Group & Synchronize");
                ui.horizontal(|ui| {
                    ui.label("Group name:");
                    ui.text_edit_singleline(&mut self.group_name);
                    if ui.button("Create & Link Selected").clicked() {
                        match pipewire::create_group(&self.group_name) {
                            Ok(sink) => {
                                let mut linked = 0;
                                for node in &self.selected_sinks {
                                    if let Err(e) = pipewire::link_to_group(&self.group_name, node) {
                                        self.status_msg = format!("Link error: {e}");
                                    } else {
                                        linked += 1;
                                    }
                                }
                                self.active_group = self.group_name.clone();
                                self.status_msg = format!(
                                    "Group '{sink}' ready ({linked} sink(s) linked)"
                                );
                                self.refresh_all();
                            }
                            Err(e) => self.status_msg = format!("Create group failed: {e}"),
                        }
                    }
                });

                ui.label("Select speakers to group:");
                for sink in &self.sinks {
                    if sink.is_group {
                        continue;
                    }
                    let mut checked = self.selected_sinks.contains(&sink.node_name);
                    let tag = if sink.is_bluetooth { "[BT]" } else { "[LOCAL]" };
                    if ui
                        .checkbox(&mut checked, format!("{tag} {}", sink.description))
                        .changed()
                    {
                        if checked {
                            self.selected_sinks.insert(sink.node_name.clone());
                        } else {
                            self.selected_sinks.remove(&sink.node_name);
                        }
                    }
                }

                ui.separator();
                ui.heading("Unsynchronize & Ungroup");
                ui.horizontal(|ui| {
                    ui.label("Group:");
                    ui.text_edit_singleline(&mut self.active_group);
                    ui.label("Speaker node:");
                    ui.text_edit_singleline(&mut self.unlink_target);
                    if ui.button("Unlink").clicked() {
                        match pipewire::unlink_from_group(&self.active_group, &self.unlink_target) {
                            Ok(()) => {
                                self.status_msg = format!(
                                    "Unlinked '{}' from '{}'",
                                    self.unlink_target, self.active_group
                                );
                            }
                            Err(e) => self.status_msg = format!("Unlink failed: {e}"),
                        }
                    }
                    if ui.button("Remove Group").clicked() {
                        match pipewire::remove_group(&self.active_group) {
                            Ok(()) => {
                                self.status_msg = format!("Removed group '{}'", self.active_group);
                                self.refresh_all();
                            }
                            Err(e) => self.status_msg = format!("Remove failed: {e}"),
                        }
                    }
                });

                ui.separator();
                ui.heading("Latency Sync (ms)");
                for sink in self.sinks.clone() {
                    if sink.is_group {
                        continue;
                    }
                    let delay = self.delays_ms.entry(sink.id).or_insert(0);
                    ui.horizontal(|ui| {
                        ui.label(&sink.description);
                        let slider = egui::Slider::new(delay, -250..=250).suffix(" ms");
                        if ui.add(slider).changed() {
                            if let Err(e) = pipewire::set_delay_ms(sink.id, *delay) {
                                self.status_msg = format!("Sync error: {e}");
                            } else {
                                self.status_msg =
                                    format!("Set {}ms delay on {}", *delay, sink.description);
                            }
                        }
                    });
                }
            });
        });
    }
}

fn main() -> eframe::Result<()> {
    let rt = tokio::runtime::Runtime::new().expect("Failed to start Tokio runtime");
    let handle = rt.handle().clone();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([540.0, 460.0]),
        ..Default::default()
    };

    eframe::run_native(
        "simplify",
        options,
        Box::new(move |_cc| Ok(Box::new(SimplifyAppApp::new(handle)))),
    )
}