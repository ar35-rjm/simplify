use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::process::{Command, Output};

#[derive(Debug, Clone)]
pub struct AudioSink {
    pub id: u64,
    pub node_name: String,
    pub description: String,
    pub is_bluetooth: bool,
    pub is_group: bool,
}

/// Backend-agnostic view of the audio graph, used by `core::state` and fakes.
#[derive(Debug, Clone, Default)]
pub struct AudioSnapshot {
    pub sinks: Vec<AudioSink>,
    pub links: Vec<(u64, u64)>,
    pub delays_ms: HashMap<u64, i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortKind {
    Monitor,
    Playback,
}

#[derive(Debug, Clone)]
pub struct AudioPort {
    pub node_name: String,
    pub name: String,
    pub kind: PortKind,
}

/// A parsed `pw-dump` snapshot. Parsing the dump once lets callers avoid
/// spawning one process per query.
pub struct Dump {
    objects: Vec<Value>,
}

/// Run a helper binary, turning non-zero exits (and stderr) into useful errors.
fn run(program: &str, args: &[&str]) -> Result<Output> {
    let out = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("Failed to execute {program}"))?;
    if out.status.success() {
        return Ok(out);
    }

    let command = if args.is_empty() {
        program.to_string()
    } else {
        format!("{program} {}", args.join(" "))
    };
    let detail = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let detail = if detail.is_empty() {
        format!("exit status {}", out.status)
    } else {
        detail
    };
    bail!("{command} failed: {detail}")
}

pub fn dump() -> Result<Dump> {
    let out = run("pw-dump", &[])?;
    let objects = serde_json::from_slice(&out.stdout).context("Failed to parse pw-dump output")?;
    Ok(Dump { objects })
}

/// `pactl` module arguments use shell-like quoting. Escape a value so a group
/// name containing quotes or spaces is passed through as one argument.
fn quote_module_arg(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn group_sink_name(group_name: &str) -> String {
    format!("simplify.{}", sanitize(group_name))
}

/// Map arbitrary user input to a stable, non-empty PipeWire node name.
fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('_');
    if cleaned.is_empty() {
        "group".to_string()
    } else {
        cleaned.to_string()
    }
}

fn as_node_id(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|n| u64::try_from(n).ok()))
        .or_else(|| value.as_str().and_then(|s| s.parse().ok()))
}

/// Find a `latency.offset` number anywhere in a ProcessLatency parameter tree.
fn find_latency_offset(value: &Value) -> Option<i64> {
    match value {
        Value::Object(map) => {
            if let Some(offset) = map.get("latency.offset") {
                if let Some(n) = offset.as_i64() {
                    return Some(n);
                }
                if let Some(n) = offset.as_u64() {
                    return Some(n as i64);
                }
            }
            map.values().find_map(find_latency_offset)
        }
        Value::Array(items) => items.iter().find_map(find_latency_offset),
        _ => None,
    }
}

impl Dump {
    pub fn sinks(&self) -> Vec<AudioSink> {
        let mut sinks = Vec::new();
        for obj in &self.objects {
            if obj["type"].as_str() != Some("PipeWire:Interface:Node") {
                continue;
            }
            let props = &obj["info"]["props"];
            if props["media.class"].as_str() != Some("Audio/Sink") {
                continue;
            }
            let Some(id) = obj["id"].as_u64() else {
                continue;
            };
            let node_name = props["node.name"].as_str().unwrap_or("").to_string();
            if node_name.is_empty() {
                continue;
            }
            let description = props["node.description"]
                .as_str()
                .filter(|s| !s.is_empty())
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
        sinks.sort_by(|a, b| a.description.cmp(&b.description).then(a.id.cmp(&b.id)));
        sinks
    }

    pub fn ports(&self) -> Vec<AudioPort> {
        let mut node_names = HashMap::new();
        for obj in &self.objects {
            if obj["type"].as_str() == Some("PipeWire:Interface:Node") {
                if let (Some(id), Some(name)) = (
                    obj["id"].as_u64(),
                    obj["info"]["props"]["node.name"].as_str(),
                ) {
                    node_names.insert(id, name.to_string());
                }
            }
        }

        let mut ports = Vec::new();
        for obj in &self.objects {
            if obj["type"].as_str() != Some("PipeWire:Interface:Port") {
                continue;
            }
            let props = &obj["info"]["props"];
            let Some(node_id) = props["node.id"]
                .as_u64()
                .or_else(|| as_node_id(&obj["node.id"]))
            else {
                continue;
            };
            let (Some(node_name), Some(name)) =
                (node_names.get(&node_id), props["port.name"].as_str())
            else {
                continue;
            };
            let kind = if name.starts_with("monitor") {
                PortKind::Monitor
            } else if name.starts_with("playback") {
                PortKind::Playback
            } else {
                continue;
            };
            ports.push(AudioPort {
                node_name: node_name.clone(),
                name: name.to_string(),
                kind,
            });
        }
        ports
    }

    /// Output node id -> input node id for every PipeWire link.
    pub fn links(&self) -> Vec<(u64, u64)> {
        let mut links = Vec::new();
        for obj in &self.objects {
            if obj["type"].as_str() != Some("PipeWire:Interface:Link") {
                continue;
            }
            let props = &obj["info"]["props"];
            if let (Some(output), Some(input)) = (
                as_node_id(&props["link.output.node"]),
                as_node_id(&props["link.input.node"]),
            ) {
                links.push((output, input));
            }
        }
        links
    }

    pub fn latency_offsets(&self) -> HashMap<u64, i64> {
        let mut offsets = HashMap::new();
        for obj in &self.objects {
            if obj["type"].as_str() != Some("PipeWire:Interface:Node") {
                continue;
            }
            let Some(id) = obj["id"].as_u64() else {
                continue;
            };
            let params = &obj["info"]["params"]["ProcessLatency"];
            if let Some(offset) = find_latency_offset(params) {
                offsets.insert(id, offset);
            }
        }
        offsets
    }

    pub fn snapshot(&self) -> AudioSnapshot {
        AudioSnapshot {
            sinks: self.sinks(),
            links: self.links(),
            delays_ms: self.latency_offsets(),
        }
    }
}

pub fn list_sinks() -> Result<Vec<AudioSink>> {
    Ok(dump()?.sinks())
}

pub fn list_ports() -> Result<Vec<AudioPort>> {
    Ok(dump()?.ports())
}

pub fn link_nodes() -> Result<Vec<(u64, u64)>> {
    Ok(dump()?.links())
}

pub fn latency_offsets() -> Result<HashMap<u64, i64>> {
    Ok(dump()?.latency_offsets())
}

pub fn snapshot() -> Result<AudioSnapshot> {
    Ok(dump()?.snapshot())
}

/// Create a native PipeWire null-audio-sink node. `object.linger` keeps the
/// node alive after the short-lived `pw-cli` client disconnects.
pub fn create_group(group_name: &str) -> Result<String> {
    let sink_name = group_sink_name(group_name);
    if list_sinks()?.iter().any(|s| s.node_name == sink_name) {
        return Ok(sink_name);
    }

    let description = quote_module_arg(&format!("Group:{group_name}"));
    let props = format!(
        "{{ factory.name = support.null-audio-sink; node.name = \"{sink_name}\"; node.description = {description}; media.class = \"Audio/Sink\"; audio.position = [ FL FR ]; object.linger = true; }}"
    );
    run("pw-cli", &["create-node", "adapter", &props])
        .context("Failed to create virtual sink via pw-cli")?;
    Ok(sink_name)
}

pub fn remove_group(group_name: &str) -> Result<()> {
    let sink_name = group_sink_name(group_name);
    let ids: Vec<String> = list_sinks()?
        .into_iter()
        .filter(|s| s.node_name == sink_name)
        .map(|s| s.id.to_string())
        .collect();

    if ids.is_empty() {
        return Err(anyhow!("No group named '{group_name}' was found"));
    }
    for id in ids {
        run("pw-cli", &["destroy", &id])
            .with_context(|| format!("Failed to destroy group node {id}"))?;
    }
    Ok(())
}

fn channel_suffix<'a>(port_name: &'a str, prefix: &str) -> Option<&'a str> {
    port_name
        .strip_prefix(prefix)
        .map(|rest| rest.trim_start_matches('_'))
        .filter(|channel| !channel.is_empty())
}

fn pairs_from_ports(
    ports: &[AudioPort],
    group_node: &str,
    target_node: &str,
) -> Vec<(String, String)> {
    let monitors: Vec<&AudioPort> = ports
        .iter()
        .filter(|p| p.node_name == group_node && p.kind == PortKind::Monitor)
        .collect();
    let playbacks: Vec<&AudioPort> = ports
        .iter()
        .filter(|p| p.node_name == target_node && p.kind == PortKind::Playback)
        .collect();

    let mut pairs = Vec::new();
    for monitor in monitors {
        let Some(channel) = channel_suffix(&monitor.name, "monitor") else {
            continue;
        };
        if let Some(playback) = playbacks
            .iter()
            .find(|p| channel_suffix(&p.name, "playback") == Some(channel))
        {
            pairs.push((
                format!("{}:{}", monitor.node_name, monitor.name),
                format!("{}:{}", playback.node_name, playback.name),
            ));
        }
    }
    pairs
}

/// Fallback for older PipeWire versions that don't expose Port objects.
fn fallback_pairs(group_node: &str, target_node: &str) -> Vec<(String, String)> {
    ["FL", "FR"]
        .iter()
        .map(|channel| {
            (
                format!("{group_node}:monitor_{channel}"),
                format!("{target_node}:playback_{channel}"),
            )
        })
        .collect()
}

fn link_pairs(group_node: &str, target_node: &str) -> Vec<(String, String)> {
    match dump() {
        Ok(dump) => {
            let pairs = pairs_from_ports(&dump.ports(), group_node, target_node);
            if pairs.is_empty() {
                fallback_pairs(group_node, target_node)
            } else {
                pairs
            }
        }
        Err(_) => fallback_pairs(group_node, target_node),
    }
}

pub fn link_to_group(group_name: &str, target_node: &str) -> Result<()> {
    let group_sink = group_sink_name(group_name);
    for (src, dst) in link_pairs(&group_sink, target_node) {
        run("pw-link", &[src.as_str(), dst.as_str()])
            .with_context(|| format!("Failed to link {src} -> {dst}"))?;
    }
    Ok(())
}

pub fn unlink_from_group(group_name: &str, target_node: &str) -> Result<()> {
    let group_sink = group_sink_name(group_name);
    let mut errors = Vec::new();
    for (src, dst) in link_pairs(&group_sink, target_node) {
        if let Err(e) = run("pw-link", &["-d", src.as_str(), dst.as_str()]) {
            errors.push(format!("{src} -> {dst}: {e:#}"));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(anyhow!("Failed to unlink: {}", errors.join("; ")))
    }
}

pub fn set_delay_ms(node_id: u64, delay_ms: i64) -> Result<()> {
    let delay_ns = delay_ms
        .checked_mul(1_000_000)
        .ok_or_else(|| anyhow!("Latency offset is too large"))?;
    let param = format!("{{ latency.offset = {delay_ns} }}");
    run(
        "pw-cli",
        &["set-param", &node_id.to_string(), "ProcessLatency", &param],
    )
    .with_context(|| format!("Failed to set ProcessLatency on node {node_id}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sanitize_is_stable_lowercase_and_nonempty() {
        assert_eq!(sanitize("Living Room"), "living_room");
        assert_eq!(sanitize("!!!"), "group");
        assert_eq!(group_sink_name("living-room"), "simplify.living_room");
    }

    #[test]
    fn module_arg_quotes_special_characters() {
        assert_eq!(
            quote_module_arg("Group:living room"),
            "\"Group:living room\""
        );
        assert_eq!(quote_module_arg("say \"hi\""), "\"say \\\"hi\\\"\"");
    }

    #[test]
    fn latency_offset_is_found_recursively() {
        let params = json!({ "ProcessLatency": [{ "value": { "latency.offset": -12_000_000 } }] });
        assert_eq!(find_latency_offset(&params), Some(-12_000_000));
        assert_eq!(find_latency_offset(&json!({ "other": 1 })), None);
    }

    #[test]
    fn ports_are_paired_by_channel() {
        let ports = vec![
            AudioPort {
                node_name: "simplify.living_room".into(),
                name: "monitor_FL".into(),
                kind: PortKind::Monitor,
            },
            AudioPort {
                node_name: "simplify.living_room".into(),
                name: "monitor_FR".into(),
                kind: PortKind::Monitor,
            },
            AudioPort {
                node_name: "bluez_output.speaker".into(),
                name: "playback_FL".into(),
                kind: PortKind::Playback,
            },
            AudioPort {
                node_name: "bluez_output.speaker".into(),
                name: "playback_FR".into(),
                kind: PortKind::Playback,
            },
        ];
        let pairs = pairs_from_ports(&ports, "simplify.living_room", "bluez_output.speaker");
        assert_eq!(
            pairs,
            vec![
                (
                    "simplify.living_room:monitor_FL".to_string(),
                    "bluez_output.speaker:playback_FL".to_string(),
                ),
                (
                    "simplify.living_room:monitor_FR".to_string(),
                    "bluez_output.speaker:playback_FR".to_string(),
                ),
            ]
        );
    }
}
