use anyhow::{anyhow, Result};
use core::{bluez, pipewire};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "simplify", about = "Lightweight Bluetooth audio router & grouper")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// List Bluetooth devices and PipeWire audio sinks
    Devices,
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

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Devices => {
            println!("=== Bluetooth Devices ===");
            for d in bluez::list_devices().await? {
                let state = if d.connected { "CONNECTED" } else { "disconnected" };
                println!("  {} [{}] ({})", d.name, d.address, state);
            }

            println!("\n=== PipeWire Audio Sinks ===");
            for s in pipewire::list_sinks()? {
                let tag = if s.is_group {
                    "[GROUP]"
                } else if s.is_bluetooth {
                    "[BT]"
                } else {
                    "[LOCAL]"
                };
                println!("  #{} {} {} -> {}", s.id, tag, s.description, s.node_name);
            }
        }

        Commands::Connect { device } => {
            let dev = bluez::set_connection(&device, true).await?;
            println!("Connected to {} ({})", dev.name, dev.address);
        }

        Commands::Disconnect { device } => {
            let dev = bluez::set_connection(&device, false).await?;
            println!("Disconnected from {} ({})", dev.name, dev.address);
        }

        Commands::Group { name, speakers } => {
            let group_sink = pipewire::create_group(&name)?;
            let sinks = pipewire::list_sinks()?;

            for query in speakers {
                let target = resolve_sink(&sinks, &query)?;
                pipewire::link_to_group(&name, &target.node_name)?;
                println!("Linked '{}' -> '{}'", target.description, group_sink);
            }
            println!("\nSelect 'Group:{name}' as your output device in system sound settings.");
        }

        Commands::Unlink { group, speaker } => {
            let sinks = pipewire::list_sinks()?;
            let target = resolve_sink(&sinks, &speaker)?;
            pipewire::unlink_from_group(&group, &target.node_name)?;
            println!("Unlinked '{}' from group '{}'", target.description, group);
        }

        Commands::Ungroup { name } => {
            pipewire::remove_group(&name)?;
            println!("Removed group '{}'", name);
        }

        Commands::Sync { speaker, delay_ms } => {
            let sinks = pipewire::list_sinks()?;
            let target = resolve_sink(&sinks, &speaker)?;
            pipewire::set_delay_ms(target.id, delay_ms)?;
            println!("Set {}ms latency offset on '{}'", delay_ms, target.description);
        }
    }

    Ok(())
}

fn resolve_sink<'a>(
    sinks: &'a [pipewire::AudioSink],
    query: &str,
) -> Result<&'a pipewire::AudioSink> {
    let q = query.to_lowercase();
    sinks
        .iter()
        .find(|s| {
            s.node_name.to_lowercase().contains(&q)
                || s.description.to_lowercase().contains(&q)
                || s.id.to_string() == q
        })
        .ok_or_else(|| anyhow!("No audio sink matching '{query}'"))
}