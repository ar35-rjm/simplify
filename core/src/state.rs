use anyhow::{anyhow, bail, Result};
use std::collections::{HashMap, HashSet};

use crate::pipewire::{self, AudioSink};

/// Result of creating a group and linking speakers to it. Per-speaker failures
/// are reported so a front end can show which requests still need attention.
#[derive(Debug)]
pub struct GroupOutcome {
    pub group_sink: String,
    pub linked: Vec<String>,
    pub failed: Vec<(String, String)>,
}

#[derive(Debug)]
pub struct GroupMembership {
    pub group: AudioSink,
    pub members: Vec<AudioSink>,
}

#[derive(Debug)]
pub struct Snapshot {
    pub sinks: Vec<AudioSink>,
    pub memberships: Vec<GroupMembership>,
    pub delays_ms: HashMap<u64, i64>,
}

/// Prefer an exact id, then an exact name/description, then a substring match.
pub fn resolve_sink<'a>(sinks: &'a [AudioSink], query: &str) -> Result<&'a AudioSink> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        bail!("Empty audio sink query");
    }
    sinks
        .iter()
        .find(|s| s.id.to_string() == q)
        .or_else(|| sinks.iter().find(|s| s.node_name.to_lowercase() == q))
        .or_else(|| sinks.iter().find(|s| s.description.to_lowercase() == q))
        .or_else(|| {
            sinks.iter().find(|s| {
                s.node_name.to_lowercase().contains(&q) || s.description.to_lowercase().contains(&q)
            })
        })
        .ok_or_else(|| anyhow!("No audio sink matching '{query}'"))
}

pub fn create_group_with_sinks(name: &str, speakers: &[String]) -> Result<GroupOutcome> {
    let group_sink = pipewire::create_group(name)?;
    let sinks = pipewire::list_sinks()?;
    let mut linked = Vec::new();
    let mut failed = Vec::new();

    for speaker in speakers {
        match resolve_sink(&sinks, speaker) {
            Ok(target) => match pipewire::link_to_group(name, &target.node_name) {
                Ok(()) => linked.push(target.description.clone()),
                Err(e) => failed.push((speaker.clone(), format!("{e:#}"))),
            },
            Err(e) => failed.push((speaker.clone(), format!("{e:#}"))),
        }
    }

    Ok(GroupOutcome {
        group_sink,
        linked,
        failed,
    })
}

fn memberships_from(links: &[(u64, u64)], sinks: &[AudioSink]) -> Vec<GroupMembership> {
    let groups: HashMap<u64, &AudioSink> = sinks
        .iter()
        .filter(|s| s.is_group)
        .map(|s| (s.id, s))
        .collect();
    let targets: HashMap<u64, &AudioSink> = sinks
        .iter()
        .filter(|s| !s.is_group)
        .map(|s| (s.id, s))
        .collect();
    let mut members: HashMap<u64, HashSet<u64>> = HashMap::new();

    for (output, input) in links {
        if groups.contains_key(output) && targets.contains_key(input) {
            members.entry(*output).or_default().insert(*input);
        }
    }

    let mut result: Vec<GroupMembership> = groups
        .into_iter()
        .map(|(id, group)| GroupMembership {
            group: group.clone(),
            members: members
                .remove(&id)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|id| targets.get(&id).map(|s| (*s).clone()))
                .collect(),
        })
        .collect();
    result.sort_by(|a, b| a.group.description.cmp(&b.group.description));
    for membership in &mut result {
        membership
            .members
            .sort_by(|a, b| a.description.cmp(&b.description));
    }
    result
}

/// Read all UI-relevant state from a single `pw-dump` invocation.
pub fn snapshot() -> Result<Snapshot> {
    let dump = pipewire::dump()?;
    let sinks = dump.sinks();
    let memberships = memberships_from(&dump.links(), &sinks);
    let delays_ms = dump.latency_offsets();
    Ok(Snapshot {
        sinks,
        memberships,
        delays_ms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink(id: u64, name: &str, is_group: bool) -> AudioSink {
        AudioSink {
            id,
            node_name: name.to_string(),
            description: name.to_string(),
            is_bluetooth: false,
            is_group,
        }
    }

    #[test]
    fn resolves_exact_id_before_substring() {
        let sinks = vec![
            sink(7, "bluez_output.speaker_1", false),
            sink(8, "bluez_output.speaker_2", false),
        ];
        assert_eq!(resolve_sink(&sinks, "8").unwrap().id, 8);
        assert_eq!(
            resolve_sink(&sinks, "speaker_2").unwrap().id,
            8,
            "exact node name wins over substring"
        );
        assert_eq!(resolve_sink(&sinks, "speaker").unwrap().id, 7);
        assert!(resolve_sink(&sinks, "  ").is_err());
    }

    #[test]
    fn builds_memberships_from_links() {
        let sinks = vec![
            sink(1, "simplify.living_room", true),
            sink(2, "bluez_output.one", false),
            sink(3, "bluez_output.two", false),
        ];
        let memberships = memberships_from(&[(1, 2), (1, 3), (2, 3)], &sinks);
        assert_eq!(memberships.len(), 1);
        assert_eq!(memberships[0].group.id, 1);
        assert_eq!(
            memberships[0]
                .members
                .iter()
                .map(|s| s.id)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
    }
}
