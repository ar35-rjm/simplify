use anyhow::{Context, Result};
use std::collections::HashMap;
use zbus::{
    proxy,
    zvariant::{OwnedObjectPath, OwnedValue},
    Connection,
};

#[derive(Debug, Clone)]
pub struct BtDevice {
    pub path: String,
    pub address: String,
    pub name: String,
    pub connected: bool,
    pub paired: bool,
}

type Properties = HashMap<String, OwnedValue>;
type Interfaces = HashMap<String, Properties>;
type ManagedObjects = HashMap<OwnedObjectPath, Interfaces>;

#[proxy(
    interface = "org.freedesktop.DBus.ObjectManager",
    default_service = "org.bluez",
    default_path = "/"
)]
trait ObjectManager {
    fn get_managed_objects(&self) -> zbus::Result<ManagedObjects>;
}

#[proxy(interface = "org.bluez.Device1", default_service = "org.bluez")]
trait Device1 {
    fn connect(&self) -> zbus::Result<()>;
    fn disconnect(&self) -> zbus::Result<()>;
}

pub async fn list_devices() -> Result<Vec<BtDevice>> {
    let conn = Connection::system()
        .await
        .context("Failed to connect to system D-Bus")?;
    let manager = ObjectManagerProxy::new(&conn).await?;
    let objects = manager
        .get_managed_objects()
        .await
        .context("Failed to enumerate BlueZ objects")?;

    let mut devices = Vec::new();
    for (path, interfaces) in objects {
        let Some(props) = interfaces.get("org.bluez.Device1") else {
            continue;
        };
        let address = props
            .get("Address")
            .and_then(|v| v.downcast_ref::<String>().ok())
            .unwrap_or_default();
        let name = props
            .get("Alias")
            .or_else(|| props.get("Name"))
            .and_then(|v| v.downcast_ref::<String>().ok())
            .unwrap_or_else(|| address.clone());
        let connected = props
            .get("Connected")
            .and_then(|v| v.downcast_ref::<bool>().ok())
            .unwrap_or(false);
        let paired = props
            .get("Paired")
            .and_then(|v| v.downcast_ref::<bool>().ok())
            .unwrap_or(false);

        devices.push(BtDevice {
            path: path.to_string(),
            address,
            name,
            connected,
            paired,
        });
    }

    // BlueZ objects arrive from a HashMap; sort for deterministic listing and matching.
    devices.sort_by(|a, b| a.address.cmp(&b.address));
    Ok(devices)
}

/// Prefer an exact MAC address, then an exact name, then a substring match.
fn resolve_device<'a>(devices: &'a [BtDevice], query: &str) -> Option<&'a BtDevice> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return None;
    }
    devices
        .iter()
        .find(|d| d.address.to_lowercase() == q)
        .or_else(|| devices.iter().find(|d| d.name.to_lowercase() == q))
        .or_else(|| {
            devices.iter().find(|d| {
                d.address.to_lowercase().contains(&q) || d.name.to_lowercase().contains(&q)
            })
        })
}

pub async fn set_connection(query: &str, connect: bool) -> Result<BtDevice> {
    let devices = list_devices().await?;
    let target = resolve_device(&devices, query)
        .with_context(|| format!("No Bluetooth device matching '{query}'"))?
        .clone();

    let conn = Connection::system().await?;
    let proxy = Device1Proxy::builder(&conn)
        .path(target.path.as_str())?
        .build()
        .await?;

    if connect {
        proxy.connect().await.context("BlueZ connect() failed")?;
    } else {
        proxy
            .disconnect()
            .await
            .context("BlueZ disconnect() failed")?;
    }

    // Return post-operation state rather than the snapshot taken before the call.
    let mut updated = target.clone();
    updated.connected = connect;
    if let Ok(devices) = list_devices().await {
        if let Some(fresh) = devices.iter().find(|d| d.address == target.address) {
            updated = fresh.clone();
        }
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(address: &str, name: &str) -> BtDevice {
        BtDevice {
            path: format!("/org/bluez/hci0/dev_{}", address.replace(':', "_")),
            address: address.to_string(),
            name: name.to_string(),
            connected: false,
            paired: true,
        }
    }

    #[test]
    fn prefers_exact_address_over_name_substring() {
        let devices = vec![
            device("AA:BB:CC:DD:EE:FF", "Speaker"),
            device("11:22:33:44:55:66", "AA:BB:CC:DD:EE:FF copycat"),
        ];
        let found = resolve_device(&devices, "aa:bb:cc:dd:ee:ff").unwrap();
        assert_eq!(found.name, "Speaker");
    }

    #[test]
    fn falls_back_to_name_substring() {
        let devices = vec![device("AA:BB:CC:DD:EE:FF", "Living Room Speaker")];
        let found = resolve_device(&devices, "living").unwrap();
        assert_eq!(found.address, "AA:BB:CC:DD:EE:FF");
        assert!(resolve_device(&devices, "  ").is_none());
    }
}
