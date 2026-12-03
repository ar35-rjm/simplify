//! Opt-in tests that talk to real BlueZ and PipeWire.
//!
//! Run with:
//!   SIMPLIFY_TEST_SINK=<node-name> cargo test -p simplify-core --test integration -- --ignored --nocapture
//! See README.md for all environment variables.

use anyhow::{anyhow, Result};
use simplify_core::{bluez, pipewire, state, traits::SystemAudioBackend};
use std::env;

fn required_env(name: &str) -> Result<String> {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("set {name} to run this test"))
}

struct Cleanup {
    group: String,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        // Best effort: the test may already have removed the group.
        let _ = pipewire::remove_group(&self.group);
    }
}

#[test]
#[ignore = "requires a running PipeWire instance; see README.md"]
fn group_lifecycle_with_real_pipewire() -> Result<()> {
    let target = required_env("SIMPLIFY_TEST_SINK")?;
    let group_name = format!("integration-{}", std::process::id());
    let _cleanup = Cleanup {
        group: group_name.clone(),
    };

    let sinks = pipewire::list_sinks()?;
    let target_sink = state::resolve_sink(&sinks, &target)?;

    // Use the backend-level function so the test doesn't touch the user's config.
    let outcome = state::create_group_with_sinks_with(
        &SystemAudioBackend,
        &group_name,
        std::slice::from_ref(&target),
    )?;
    assert!(
        outcome.failed.is_empty(),
        "linking failed: {:?}",
        outcome.failed
    );

    let snapshot = state::snapshot()?;
    let membership = snapshot
        .memberships
        .iter()
        .find(|m| m.group.node_name == outcome.group_sink)
        .ok_or_else(|| anyhow!("group {} not found in snapshot", outcome.group_sink))?;
    assert!(
        membership.members.iter().any(|m| m.id == target_sink.id),
        "linked sink is missing from group membership"
    );

    pipewire::set_delay_ms(target_sink.id, 10)?;
    let offsets = pipewire::latency_offsets()?;
    assert!(
        offsets.contains_key(&target_sink.id),
        "ProcessLatency was not readable back from PipeWire"
    );

    pipewire::unlink_from_group(&group_name, &target_sink.node_name)?;
    let snapshot = state::snapshot()?;
    let membership = snapshot
        .memberships
        .iter()
        .find(|m| m.group.node_name == outcome.group_sink)
        .ok_or_else(|| anyhow!("group disappeared before unlink check"))?;
    assert!(membership.members.is_empty(), "speaker was not unlinked");

    pipewire::remove_group(&group_name)?;
    assert!(
        pipewire::list_sinks()?
            .iter()
            .all(|s| s.node_name != outcome.group_sink),
        "group sink still exists after removal"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires BlueZ with a paired device; see README.md"]
async fn lists_bluetooth_devices_with_real_bluez() -> Result<()> {
    let device = required_env("SIMPLIFY_TEST_BT_DEVICE")?;
    let devices = bluez::list_devices().await?;
    assert!(!devices.is_empty(), "BlueZ returned no devices");

    if env::var("SIMPLIFY_TEST_BT_CONNECT").as_deref() == Ok("1") {
        bluez::set_connection(&device, true).await?;
        bluez::set_connection(&device, false).await?;
    }
    Ok(())
}
