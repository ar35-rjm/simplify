use anyhow::{anyhow, bail, Result};
use std::collections::{HashMap, HashSet};

use crate::config::ConfigStore;
use crate::pipewire::AudioSink;
use crate::traits::{AudioBackend, SystemAudioBackend};

/// Result of creating a group and linking speakers to it. Per-speaker failures
/// are reported so a front end can show which requests still need attention.
#[derive(Debug)]
pub struct GroupOutcome {
    pub group_sink: String,
    pub linked: Vec<String>,
    /// Node names of successfully linked speakers, used to persist the group.
    pub linked_nodes: Vec<String>,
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

#[derive(Debug, Default)]
pub struct RestoreReport {
    pub restored: Vec<String>,
    pub failed: Vec<(String, String)>,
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

/// Testable variant: all audio operations go through `backend`.
pub fn snapshot_with(backend: &dyn AudioBackend) -> Result<Snapshot> {
    let raw = backend.snapshot()?;
    Ok(Snapshot {
        sinks: raw.sinks.clone(),
        memberships: memberships_from(&raw.links, &raw.sinks),
        delays_ms: raw.delays_ms,
    })
}

/// Read all UI-relevant state from a single `pw-dump` invocation.
pub fn snapshot() -> Result<Snapshot> {
    snapshot_with(&SystemAudioBackend)
}

/// Testable variant: all audio operations go through `backend` and no config is
/// touched, so failure paths can be exercised without a real audio stack.
pub fn create_group_with_sinks_with(
    backend: &dyn AudioBackend,
    name: &str,
    speakers: &[String],
) -> Result<GroupOutcome> {
    let group_sink = backend.create_group(name)?;
    let sinks = backend.snapshot()?.sinks;
    let mut linked = Vec::new();
    let mut linked_nodes = Vec::new();
    let mut failed = Vec::new();

    for speaker in speakers {
        match resolve_sink(&sinks, speaker) {
            Ok(target) => match backend.link_to_group(name, &target.node_name) {
                Ok(()) => {
                    linked.push(target.description.clone());
                    linked_nodes.push(target.node_name.clone());
                }
                Err(e) => failed.push((speaker.clone(), format!("{e:#}"))),
            },
            Err(e) => failed.push((speaker.clone(), format!("{e:#}"))),
        }
    }

    Ok(GroupOutcome {
        group_sink,
        linked,
        linked_nodes,
        failed,
    })
}

/// Create a group, link speakers, and save the desired state for later restore.
pub fn create_group_with_sinks(name: &str, speakers: &[String]) -> Result<GroupOutcome> {
    let outcome = create_group_with_sinks_with(&SystemAudioBackend, name, speakers)?;
    let store = ConfigStore::default();
    let mut config = store.load()?;
    config.upsert_group(name, outcome.linked_nodes.clone());
    store.save(&config)?;
    Ok(outcome)
}

pub fn unlink_from_group(group: &str, speaker_node: &str) -> Result<()> {
    SystemAudioBackend.unlink_from_group(group, speaker_node)?;
    let store = ConfigStore::default();
    let mut config = store.load()?;
    config.remove_member(group, speaker_node);
    store.save(&config)?;
    Ok(())
}

pub fn remove_group(name: &str) -> Result<()> {
    SystemAudioBackend.remove_group(name)?;
    let store = ConfigStore::default();
    let mut config = store.load()?;
    config.remove_group(name);
    store.save(&config)?;
    Ok(())
}

pub fn set_delay_ms(node_id: u64, delay_ms: i64) -> Result<()> {
    SystemAudioBackend.set_delay_ms(node_id, delay_ms)
}

/// Recreate saved groups when `restore_on_startup` is enabled. Unavailable
/// speakers are reported but do not abort the remaining restores.
pub fn restore_groups() -> Result<RestoreReport> {
    let config = ConfigStore::default().load()?;
    let mut report = RestoreReport::default();
    if !config.restore_on_startup {
        return Ok(report);
    }
    for group in &config.groups {
        match create_group_with_sinks_with(&SystemAudioBackend, &group.name, &group.members) {
            Ok(outcome) if outcome.failed.is_empty() => report.restored.push(group.name.clone()),
            Ok(outcome) => report.failed.push((
                group.name.clone(),
                format!(
                    "{} of {} speaker(s) could not be linked",
                    outcome.failed.len(),
                    group.members.len()
                ),
            )),
            Err(e) => report.failed.push((group.name.clone(), format!("{e:#}"))),
        }
    }
    Ok(report)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipewire::{self, AudioSnapshot};
    use std::cell::RefCell;

    fn sink(id: u64, name: &str, is_group: bool) -> AudioSink {
        AudioSink {
            id,
            node_name: name.to_string(),
            description: name.to_string(),
            is_bluetooth: false,
            is_group,
        }
    }

    struct FakeAudioBackend {
        snapshot: AudioSnapshot,
        fail_link_for: Option<String>,
        fail_create: bool,
        created: RefCell<Vec<String>>,
        linked: RefCell<Vec<(String, String)>>,
    }

    impl FakeAudioBackend {
        fn new(snapshot: AudioSnapshot) -> Self {
            Self {
                snapshot,
                fail_link_for: None,
                fail_create: false,
                created: RefCell::new(Vec::new()),
                linked: RefCell::new(Vec::new()),
            }
        }
    }

    impl AudioBackend for FakeAudioBackend {
        fn snapshot(&self) -> Result<AudioSnapshot> {
            Ok(self.snapshot.clone())
        }

        fn create_group(&self, name: &str) -> Result<String> {
            if self.fail_create {
                bail!("create failed");
            }
            self.created.borrow_mut().push(name.to_string());
            Ok(pipewire::group_sink_name(name))
        }

        fn remove_group(&self, _name: &str) -> Result<()> {
            Ok(())
        }

        fn link_to_group(&self, name: &str, target_node: &str) -> Result<()> {
            if self.fail_link_for.as_deref() == Some(target_node) {
                bail!("link failed");
            }
            self.linked
                .borrow_mut()
                .push((name.to_string(), target_node.to_string()));
            Ok(())
        }

        fn unlink_from_group(&self, _name: &str, _target_node: &str) -> Result<()> {
            Ok(())
        }

        fn set_delay_ms(&self, _node_id: u64, _delay_ms: i64) -> Result<()> {
            Ok(())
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

    #[test]
    fn snapshot_with_uses_backend_data() {
        let backend = FakeAudioBackend::new(AudioSnapshot {
            sinks: vec![
                sink(1, "simplify.living_room", true),
                sink(2, "bluez_output.one", false),
            ],
            links: vec![(1, 2)],
            delays_ms: HashMap::from([(2, -25)]),
        });
        let snapshot = snapshot_with(&backend).unwrap();
        assert_eq!(snapshot.memberships[0].members[0].id, 2);
        assert_eq!(snapshot.delays_ms[&2], -25);
    }

    #[test]
    fn links_speakers_through_backend_and_records_node_names() {
        let backend = FakeAudioBackend::new(AudioSnapshot {
            sinks: vec![sink(2, "bluez_output.one", false)],
            ..Default::default()
        });
        let outcome =
            create_group_with_sinks_with(&backend, "living-room", &["one".to_string()]).unwrap();

        assert_eq!(outcome.group_sink, "simplify.living_room");
        assert_eq!(outcome.linked, vec!["bluez_output.one"]);
        assert_eq!(outcome.linked_nodes, vec!["bluez_output.one"]);
        assert!(outcome.failed.is_empty());
        assert_eq!(
            backend.linked.borrow().as_slice(),
            &[("living-room".to_string(), "bluez_output.one".to_string())]
        );
    }

    #[test]
    fn partial_link_failure_is_reported_without_losing_successes() {
        let mut backend = FakeAudioBackend::new(AudioSnapshot {
            sinks: vec![
                sink(2, "bluez_output.one", false),
                sink(3, "bluez_output.two", false),
            ],
            ..Default::default()
        });
        backend.fail_link_for = Some("bluez_output.two".to_string());

        let outcome = create_group_with_sinks_with(
            &backend,
            "living-room",
            &["one".to_string(), "two".to_string()],
        )
        .unwrap();

        assert_eq!(outcome.linked_nodes, vec!["bluez_output.one"]);
        assert_eq!(outcome.failed.len(), 1);
        assert_eq!(outcome.failed[0].0, "two");
    }

    #[test]
    fn create_failure_propagates() {
        let mut backend = FakeAudioBackend::new(AudioSnapshot::default());
        backend.fail_create = true;
        let result = create_group_with_sinks_with(&backend, "living-room", &["one".to_string()]);
        assert!(result.is_err());
        assert!(backend.linked.borrow().is_empty());
    }
}
