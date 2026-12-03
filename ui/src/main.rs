use eframe::egui;
use simplify_core::{
    bluez::{self, BtDevice},
    pipewire::{self, AudioSink},
    state::{self, GroupMembership, GroupOutcome, RestoreReport, Snapshot},
};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

enum UiEvent {
    StateLoaded(Result<Snapshot, String>),
    DevicesLoaded(Result<Vec<BtDevice>, String>),
    ConnectionResult(Result<String, String>),
    GroupResult(Result<GroupOutcome, String>),
    ActionResult(Result<String, String>),
    RestoreResult(Result<RestoreReport, String>),
}

struct SimplifyApp {
    devices: Vec<BtDevice>,
    sinks: Vec<AudioSink>,
    memberships: Vec<GroupMembership>,
    delays_ms: HashMap<u64, i64>,
    selected_sinks: HashSet<String>,
    group_name: String,
    unlink_target: String,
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
            memberships: Vec::new(),
            delays_ms: HashMap::new(),
            selected_sinks: HashSet::new(),
            group_name: "living-room".to_string(),
            unlink_target: String::new(),
            status_msg: "Ready".to_string(),
            last_refresh: Instant::now(),
            rt_handle,
            tx,
            rx,
        };
        app.refresh_all();
        app.restore_if_configured();
        app
    }

    /// Restore saved groups once at startup if the config opts in.
    fn restore_if_configured(&self) {
        let tx = self.tx.clone();
        self.rt_handle.spawn_blocking(move || {
            let result = state::restore_groups().map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::RestoreResult(result));
        });
    }

    /// Refresh PipeWire state on a blocking thread and BlueZ state on the
    /// async runtime. Neither call is allowed to stall a UI frame.
    fn refresh_all(&mut self) {
        self.last_refresh = Instant::now();

        let tx = self.tx.clone();
        self.rt_handle.spawn_blocking(move || {
            let result = state::snapshot().map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::StateLoaded(result));
        });

        let tx = self.tx.clone();
        self.rt_handle.spawn(async move {
            let result = bluez::list_devices().await.map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::DevicesLoaded(result));
        });
    }

    fn toggle_bt(&mut self, address: String, connect: bool) {
        let tx = self.tx.clone();
        let label = if connect {
            "Connecting"
        } else {
            "Disconnecting"
        };
        self.status_msg = format!("{label} {address}...");

        self.rt_handle.spawn(async move {
            let result = bluez::set_connection(&address, connect)
                .await
                .map(|dev| {
                    let action = if connect { "Connected" } else { "Disconnected" };
                    format!("{action} {}", dev.name)
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::ConnectionResult(result));
        });
    }

    fn create_group(&mut self) {
        let name = self.group_name.trim().to_string();
        if name.is_empty() {
            self.status_msg = "Group name cannot be empty".to_string();
            return;
        }
        let speakers: Vec<String> = self.selected_sinks.iter().cloned().collect();
        if speakers.is_empty() {
            self.status_msg = "Select at least one speaker first".to_string();
            return;
        }
        self.status_msg = format!("Creating group '{name}'...");

        let tx = self.tx.clone();
        self.rt_handle.spawn_blocking(move || {
            let result =
                state::create_group_with_sinks(&name, &speakers).map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::GroupResult(result));
        });
    }

    fn unlink(&mut self) {
        let group = self.group_name.trim().to_string();
        let target = self.unlink_target.clone();
        if group.is_empty() || target.is_empty() {
            self.status_msg = "Select a group and a linked speaker first".to_string();
            return;
        }
        self.status_msg = format!("Unlinking '{target}' from '{group}'...");

        let tx = self.tx.clone();
        self.rt_handle.spawn_blocking(move || {
            let result = state::unlink_from_group(&group, &target)
                .map(|()| format!("Unlinked '{target}' from '{group}'"))
                .map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::ActionResult(result));
        });
    }

    fn ungroup(&mut self) {
        let group = self.group_name.trim().to_string();
        if group.is_empty() {
            self.status_msg = "Group name cannot be empty".to_string();
            return;
        }
        self.status_msg = format!("Removing group '{group}'...");

        let tx = self.tx.clone();
        self.rt_handle.spawn_blocking(move || {
            let result = state::remove_group(&group)
                .map(|()| format!("Removed group '{group}'"))
                .map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::ActionResult(result));
        });
    }

    fn apply_delay(&mut self, node_id: u64, delay_ms: i64) {
        self.status_msg = format!("Applying {delay_ms}ms offset...");

        let tx = self.tx.clone();
        self.rt_handle.spawn_blocking(move || {
            let result = state::set_delay_ms(node_id, delay_ms)
                .map(|()| format!("Set {delay_ms}ms delay on node {node_id}"))
                .map_err(|e| e.to_string());
            let _ = tx.send(UiEvent::ActionResult(result));
        });
    }

    fn poll_events(&mut self) {
        let mut needs_refresh = false;
        while let Ok(event) = self.rx.try_recv() {
            match event {
                UiEvent::StateLoaded(Ok(snapshot)) => {
                    let Snapshot {
                        sinks,
                        memberships,
                        delays_ms,
                    } = snapshot;
                    if !delays_ms.is_empty() {
                        self.delays_ms = delays_ms;
                    }
                    let available: HashSet<String> =
                        sinks.iter().map(|s| s.node_name.clone()).collect();
                    self.selected_sinks.retain(|name| available.contains(name));
                    self.sinks = sinks;
                    self.memberships = memberships;
                }
                UiEvent::StateLoaded(Err(err)) => {
                    self.status_msg = format!("PipeWire error: {err}")
                }
                UiEvent::DevicesLoaded(Ok(devices)) => self.devices = devices,
                UiEvent::DevicesLoaded(Err(err)) => self.status_msg = format!("BlueZ error: {err}"),
                UiEvent::ConnectionResult(Ok(msg)) => {
                    self.status_msg = msg;
                    needs_refresh = true;
                }
                UiEvent::ConnectionResult(Err(err)) => self.status_msg = format!("Error: {err}"),
                UiEvent::GroupResult(Ok(outcome)) => {
                    self.status_msg = format!(
                        "Group '{}' ready ({} linked, {} failed)",
                        outcome.group_sink,
                        outcome.linked.len(),
                        outcome.failed.len()
                    );
                    needs_refresh = true;
                }
                UiEvent::GroupResult(Err(err)) => self.status_msg = format!("Group failed: {err}"),
                UiEvent::ActionResult(Ok(msg)) => {
                    self.status_msg = msg;
                    needs_refresh = true;
                }
                UiEvent::ActionResult(Err(err)) => self.status_msg = format!("Error: {err}"),
                UiEvent::RestoreResult(Ok(report)) => {
                    if !report.restored.is_empty() || !report.failed.is_empty() {
                        self.status_msg = format!(
                            "Restored {} group(s), {} failed",
                            report.restored.len(),
                            report.failed.len()
                        );
                        needs_refresh = true;
                    }
                }
                UiEvent::RestoreResult(Err(err)) => {
                    self.status_msg = format!("Restore failed: {err}")
                }
            }
        }
        if needs_refresh || self.last_refresh.elapsed() > Duration::from_secs(5) {
            self.refresh_all();
        }
    }
}

impl eframe::App for SimplifyApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_events();
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("simplify");
                ui.separator();
                if ui.button("Refresh").clicked() {
                    self.refresh_all();
                }
                ui.label(&self.status_msg);
            });
        });

        egui::CentralPanel::default().show(ui, |ui| {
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
                        self.create_group();
                    }
                });

                ui.label("Select speakers to group:");
                for sink in self.sinks.clone() {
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
                let group_node = pipewire::group_sink_name(self.group_name.trim());
                let candidates: Vec<(String, String)> = self
                    .memberships
                    .iter()
                    .find(|m| m.group.node_name == group_node)
                    .map(|m| {
                        m.members
                            .iter()
                            .map(|s| (s.node_name.clone(), s.description.clone()))
                            .collect()
                    })
                    .unwrap_or_default();

                if candidates.is_empty() {
                    ui.label("No speakers are linked to this group.");
                } else {
                    if !candidates
                        .iter()
                        .any(|(node, _)| node == &self.unlink_target)
                    {
                        self.unlink_target = candidates[0].0.clone();
                    }
                    let selected = candidates
                        .iter()
                        .find(|(node, _)| node == &self.unlink_target)
                        .map(|(_, description)| description.clone())
                        .unwrap_or_else(|| self.unlink_target.clone());
                    egui::ComboBox::from_label("Linked speaker")
                        .selected_text(selected)
                        .show_ui(ui, |ui| {
                            for (node, description) in &candidates {
                                ui.selectable_value(
                                    &mut self.unlink_target,
                                    node.clone(),
                                    description.as_str(),
                                );
                            }
                        });
                }
                ui.horizontal(|ui| {
                    if ui.button("Unlink").clicked() {
                        self.unlink();
                    }
                    if ui.button("Remove Group").clicked() {
                        self.ungroup();
                    }
                });

                ui.separator();
                ui.heading("Latency Sync (ms)");
                for sink in self.sinks.clone() {
                    if sink.is_group {
                        continue;
                    }
                    let mut value = *self.delays_ms.get(&sink.id).unwrap_or(&0);
                    ui.horizontal(|ui| {
                        ui.label(&sink.description);
                        let response =
                            ui.add(egui::Slider::new(&mut value, -250..=250).suffix(" ms"));
                        if response.changed() {
                            self.delays_ms.insert(sink.id, value);
                        }
                        if response.drag_stopped() {
                            self.apply_delay(sink.id, value);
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
        viewport: egui::ViewportBuilder::default().with_inner_size([540.0, 520.0]),
        ..Default::default()
    };

    eframe::run_native(
        "simplify",
        options,
        Box::new(move |_cc| Ok(Box::new(SimplifyApp::new(handle)))),
    )
}
