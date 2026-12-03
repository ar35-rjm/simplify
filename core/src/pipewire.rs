use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::process::Command;

#[derive(Debug, Clone)]
pub struct AudioSink {
    pub id: u64,
    pub node_name: String,
    pub description: String,
    pub is_bluetooth: bool,
    pub is_group: bool,
}

pub fn list_sinks() -> Result<Vec<AudioSink>> {
    let out = Command::new("pw-dump")
        .output()
        .context("Failed to execute pw-dump")?;
    let objects: Vec<Value> = serde_json::from_slice(&out.stdout)?;

    let mut sinks = Vec::new();
    for obj in objects {
        if obj["type"] != "PipeWire:Interface:Node" {
            continue;
        }
        let props = &obj["info"]["props"];
        if props["media.class"] == "Audio/Sink" {
            let id = obj["id"].as_u64().unwrap_or(0);
            let node_name = props["node.name"].as_str().unwrap_or("").to_string();
            let description = props["node.description"]
                .as_str()
                .unwrap_or(&node_name)
                .to_string();

            sinks.push(AudioSink {
                id,
                is_bluetooth: node_name.starts_with("bluez_output."),
                is_group: node_name.starts_with("simplify."),
                node_name,
                description,
            });
        }
    }
    Ok(sinks)
}

pub fn create_group(group_name: &str) -> Result<String> {
    let sink_name = format!("simplify.{}", sanitize(group_name));
    let existing = list_sinks()?;
    if existing.iter().any(|s| s.node_name == sink_name) {
        return Ok(sink_name);
    }

    let status = Command::new("pactl")
        .args([
            "load-module",
            "module-null-sink",
            &format!("sink_name={sink_name}"),
            &format!("sink_properties=device.description=\"Group:{group_name}\""),
        ])
        .status()
        .context("Failed to create virtual sink via pactl")?;

    if !status.success() {
        return Err(anyhow!("pactl failed to load module-null-sink"));
    }
    Ok(sink_name)
}

pub fn remove_group(group_name: &str) -> Result<()> {
    let sink_name = format!("simplify.{}", sanitize(group_name));
    let out = Command::new("pactl")
        .args(["list", "short", "modules"])
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout);

    for line in text.lines() {
        if line.contains(&sink_name) {
            if let Some(mod_id) = line.split_whitespace().next() {
                Command::new("pactl")
                    .args(["unload-module", mod_id])
                    .status()?;
            }
        }
    }
    Ok(())
}

pub fn link_to_group(group_name: &str, target_node: &str) -> Result<()> {
    let group_sink = format!("simplify.{}", sanitize(group_name));
    for ch in ["FL", "FR"] {
        let src = format!("{group_sink}:monitor_{ch}");
        let dst = format!("{target_node}:playback_{ch}");
        let status = Command::new("pw-link").args([&src, &dst]).status()?;
        if !status.success() {
            return Err(anyhow!("Failed to link {src} -> {dst}"));
        }
    }
    Ok(())
}

pub fn unlink_from_group(group_name: &str, target_node: &str) -> Result<()> {
    let group_sink = format!("simplify.{}", sanitize(group_name));
    for ch in ["FL", "FR"] {
        let src = format!("{group_sink}:monitor_{ch}");
        let dst = format!("{target_node}:playback_{ch}");
        let _ = Command::new("pw-link").args(["-d", &src, &dst]).status();
    }
    Ok(())
}

pub fn set_delay_ms(node_id: u64, delay_ms: i64) -> Result<()> {
    let delay_ns = delay_ms * 1_000_000;
    let param = format!("{{ latency.offset = {delay_ns} }}");
    let status = Command::new("pw-cli")
        .args(["set-param", &node_id.to_string(), "ProcessLatency", &param])
        .status()?;

    if !status.success() {
        return Err(anyhow!("Failed to set ProcessLatency on node {node_id}"));
    }
    Ok(())
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect()
}