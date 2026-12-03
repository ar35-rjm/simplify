use anyhow::Result;
use clap::{Parser, Subcommand};
use serde_json::{json, Value};
use simplify_core::{bluez, pipewire, state};

#[derive(Parser)]
#[command(
    name = "simplify",
    about = "Lightweight Bluetooth audio router & grouper",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
    /// Print machine-readable JSON instead of human-readable text
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Commands {
    /// List Bluetooth devices and PipeWire audio sinks
    Devices,
    /// List speaker groups and their linked members
    Groups,
    /// Connect to a Bluetooth device by name or MAC address
    Connect { device: String },
    /// Disconnect a Bluetooth device
    Disconnect { device: String },
    /// Create a synchronized speaker group and link Bluetooth sinks to it
    Group {
        name: String,
        #[arg(required = true)]
        speakers: Vec<String>,
    },
    /// Remove a speaker from a group (unsynchronize)
    Unlink { group: String, speaker: String },
    /// Destroy a group sink completely
    Ungroup { name: String },
    /// Set latency offset in milliseconds on a sink to sync audio
    Sync { speaker: String, delay_ms: i64 },
}

fn emit(json_mode: bool, message: impl AsRef<str>, value: Value) -> Result<()> {
    if json_mode {
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        println!("{}", message.as_ref());
    }
    Ok(())
}

fn groups_json(groups: &[state::GroupMembership]) -> Value {
    json!(groups
        .iter()
        .map(|g| json!({
            "name": g.group.node_name,
            "description": g.group.description,
            "members": g.members.iter().map(|m| json!({
                "id": m.id,
                "name": m.node_name,
                "description": m.description,
            })).collect::<Vec<_>>(),
        }))
        .collect::<Vec<_>>())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Devices => {
            let devices = bluez::list_devices().await?;
            let snapshot = state::snapshot()?;
            let sinks = &snapshot.sinks;

            if cli.json {
                emit(
                    true,
                    "",
                    json!({
                        "devices": devices.iter().map(|d| json!({
                            "name": d.name,
                            "address": d.address,
                            "connected": d.connected,
                            "paired": d.paired,
                        })).collect::<Vec<_>>(),
                        "sinks": sinks.iter().map(|s| json!({
                            "id": s.id,
                            "name": s.node_name,
                            "description": s.description,
                            "type": if s.is_group { "group" } else if s.is_bluetooth { "bluetooth" } else { "local" },
                        })).collect::<Vec<_>>(),
                        "groups": groups_json(&snapshot.memberships),
                    }),
                )?;
            } else {
                let mut message = String::from("=== Bluetooth Devices ===\n");
                for d in &devices {
                    let state = if d.connected {
                        "CONNECTED"
                    } else {
                        "disconnected"
                    };
                    message.push_str(&format!("  {} [{}] ({})\n", d.name, d.address, state));
                }
                message.push_str("\n=== PipeWire Audio Sinks ===\n");
                for s in sinks {
                    let tag = if s.is_group {
                        "[GROUP]"
                    } else if s.is_bluetooth {
                        "[BT]"
                    } else {
                        "[LOCAL]"
                    };
                    message.push_str(&format!(
                        "  #{} {} {} -> {}\n",
                        s.id, tag, s.description, s.node_name
                    ));
                }
                emit(false, message.trim_end(), Value::Null)?;
            }
        }

        Commands::Groups => {
            let snapshot = state::snapshot()?;
            if cli.json {
                emit(true, "", groups_json(&snapshot.memberships))?;
            } else {
                let mut message = String::from("=== Speaker Groups ===\n");
                for group in &snapshot.memberships {
                    message.push_str(&format!(
                        "  {} [{}]\n",
                        group.group.description, group.group.node_name
                    ));
                    if group.members.is_empty() {
                        message.push_str("    (no linked speakers)\n");
                    } else {
                        for member in &group.members {
                            message.push_str(&format!(
                                "    - {} ({})\n",
                                member.description, member.node_name
                            ));
                        }
                    }
                }
                if snapshot.memberships.is_empty() {
                    message.push_str("  No groups found.\n");
                }
                emit(false, message.trim_end(), Value::Null)?;
            }
        }

        Commands::Connect { device } => {
            let dev = bluez::set_connection(&device, true).await?;
            emit(
                cli.json,
                format!("Connected to {} ({})", dev.name, dev.address),
                json!({ "name": dev.name, "address": dev.address, "connected": dev.connected }),
            )?;
        }

        Commands::Disconnect { device } => {
            let dev = bluez::set_connection(&device, false).await?;
            emit(
                cli.json,
                format!("Disconnected from {} ({})", dev.name, dev.address),
                json!({ "name": dev.name, "address": dev.address, "connected": dev.connected }),
            )?;
        }

        Commands::Group { name, speakers } => {
            let outcome = state::create_group_with_sinks(&name, &speakers)?;
            let mut message = format!(
                "Group '{}' ready ({} sink(s) linked)",
                outcome.group_sink,
                outcome.linked.len()
            );
            if !outcome.failed.is_empty() {
                message.push_str("\nFailed links:\n");
                for (speaker, error) in &outcome.failed {
                    message.push_str(&format!("  {speaker}: {error}\n"));
                }
            }
            message.push_str(&format!(
                "\nSelect 'Group:{name}' as your output device in system sound settings."
            ));
            emit(
                cli.json,
                message,
                json!({
                    "group": outcome.group_sink,
                    "linked": outcome.linked,
                    "failed": outcome.failed,
                }),
            )?;
        }

        Commands::Unlink { group, speaker } => {
            let sinks = pipewire::list_sinks()?;
            let target = state::resolve_sink(&sinks, &speaker)?;
            state::unlink_from_group(&group, &target.node_name)?;
            emit(
                cli.json,
                format!("Unlinked '{}' from group '{}'", target.description, group),
                json!({ "group": group, "speaker": target.node_name }),
            )?;
        }

        Commands::Ungroup { name } => {
            state::remove_group(&name)?;
            emit(
                cli.json,
                format!("Removed group '{name}'"),
                json!({ "group": name, "removed": true }),
            )?;
        }

        Commands::Sync { speaker, delay_ms } => {
            let sinks = pipewire::list_sinks()?;
            let target = state::resolve_sink(&sinks, &speaker)?;
            state::set_delay_ms(target.id, delay_ms)?;
            emit(
                cli.json,
                format!(
                    "Set {}ms latency offset on '{}'",
                    delay_ms, target.description
                ),
                json!({
                    "speaker": target.node_name,
                    "node_id": target.id,
                    "delay_ms": delay_ms,
                }),
            )?;
        }
    }

    Ok(())
}
