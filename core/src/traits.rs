use anyhow::Result;
use std::future::Future;

use crate::{
    bluez::{self, BtDevice},
    pipewire::{self, AudioSnapshot},
};

/// The audio operations needed by the state layer. Factories can supply fakes
/// in tests; production uses `SystemAudioBackend`.
pub trait AudioBackend {
    fn snapshot(&self) -> Result<AudioSnapshot>;
    fn create_group(&self, name: &str) -> Result<String>;
    fn remove_group(&self, name: &str) -> Result<()>;
    fn link_to_group(&self, name: &str, target_node: &str) -> Result<()>;
    fn unlink_from_group(&self, name: &str, target_node: &str) -> Result<()>;
    fn set_delay_ms(&self, node_id: u64, delay_ms: i64) -> Result<()>;
}

pub struct SystemAudioBackend;

impl AudioBackend for SystemAudioBackend {
    fn snapshot(&self) -> Result<AudioSnapshot> {
        pipewire::snapshot()
    }

    fn create_group(&self, name: &str) -> Result<String> {
        pipewire::create_group(name)
    }

    fn remove_group(&self, name: &str) -> Result<()> {
        pipewire::remove_group(name)
    }

    fn link_to_group(&self, name: &str, target_node: &str) -> Result<()> {
        pipewire::link_to_group(name, target_node)
    }

    fn unlink_from_group(&self, name: &str, target_node: &str) -> Result<()> {
        pipewire::unlink_from_group(name, target_node)
    }

    fn set_delay_ms(&self, node_id: u64, delay_ms: i64) -> Result<()> {
        pipewire::set_delay_ms(node_id, delay_ms)
    }
}

/// Bluetooth operations, abstracted so tests can supply a fake device list.
pub trait BluetoothBackend {
    fn list_devices(&self) -> impl Future<Output = Result<Vec<BtDevice>>> + Send;
    fn set_connection(
        &self,
        query: &str,
        connect: bool,
    ) -> impl Future<Output = Result<BtDevice>> + Send;
}

pub struct SystemBluetoothBackend;

impl BluetoothBackend for SystemBluetoothBackend {
    async fn list_devices(&self) -> Result<Vec<BtDevice>> {
        bluez::list_devices().await
    }

    async fn set_connection(&self, query: &str, connect: bool) -> Result<BtDevice> {
        bluez::set_connection(query, connect).await
    }
}
