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

#[proxy(
    interface = "org.freedesktop.DBus.ObjectManager",
    default_service = "org.bluez",
    default_path = "/"
)]
trait ObjectManager {
    fn get_managed_objects(
        &self,
    ) -> zbus::Result<HashMap<OwnedObjectPath, HashMap<String, HashMap<String, OwnedValue>>>>;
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
    let objects = manager.get_managed_objects().await?;

    let mut devices = Vec::new();
    for (path, interfaces) in objects {
        if let Some(props) = interfaces.get("org.bluez.Device1") {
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
    }
    Ok(devices)
}

pub async fn set_connection(query: &str, connect: bool) -> Result<BtDevice> {
    let devices = list_devices().await?;
    let q = query.to_lowercase();
    let target = devices
        .into_iter()
        .find(|d| d.address.to_lowercase() == q || d.name.to_lowercase().contains(&q))
        .with_context(|| format!("No Bluetooth device matching '{query}'"))?;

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

    Ok(target)
}