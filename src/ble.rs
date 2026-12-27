//! Bluetooth transport: finds a GAN cube, connects, and runs a [`Tracker`]
//! over its notifications.

use std::time::{Duration, Instant};

use btleplug::api::{Central, CentralEvent, CharPropFlags, Manager as _, Peripheral as _, ScanFilter, WriteType};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures::StreamExt;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::Error;
use crate::gan::packet::{self, Command};
use crate::gan::{Crypter, CubeEvent, Output, Tracker};

pub const SERVICE: Uuid = Uuid::from_u128(0x00000010_0000_fff7_fff6_fff5fff4fff0);
pub const COMMAND_CHAR: Uuid = Uuid::from_u128(0x0000fff5_0000_1000_8000_00805f9b34fb);
pub const STATE_CHAR: Uuid = Uuid::from_u128(0x0000fff6_0000_1000_8000_00805f9b34fb);

const NAME_PREFIXES: [&str; 3] = ["GAN", "MG", "AiCube"];
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// An awake cube reports its state about once a second, so this much silence
/// means the link is dead even if the system has not noticed.
const SILENCE_TIMEOUT: Duration = Duration::from_secs(5);
/// The cube answers a state request within milliseconds. If nothing decodes
/// in this long, the packets are not what we think they are.
const SYNC_TIMEOUT: Duration = Duration::from_secs(5);

pub struct FoundCube {
    pub peripheral: Peripheral,
    pub name: String,
}

/// Instructions for a running session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// The cube is being held in its home pose right now (U up, F towards the solver).
    SetHome,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionEnd {
    /// The system reported the link as closed.
    Disconnected,
    /// The cube announced it was disconnecting (it does this before sleeping).
    ClosedByCube,
    /// Nothing arrived for [`SILENCE_TIMEOUT`].
    WentSilent,
    /// Nobody is listening for events any more.
    ReceiverGone,
}

pub async fn default_adapter() -> Result<Adapter, Error> {
    let adapters = Manager::new().await?.adapters().await?;
    adapters.into_iter().next().ok_or_else(|| "no Bluetooth adapter found".into())
}

/// Scans until a GAN cube shows up. Never gives up; wrap it in a timeout if needed.
pub async fn find_cube(adapter: &Adapter) -> Result<FoundCube, Error> {
    adapter.start_scan(ScanFilter::default()).await?;
    loop {
        for peripheral in adapter.peripherals().await? {
            let Some(properties) = peripheral.properties().await? else {
                continue;
            };
            let Some(name) = properties.local_name else {
                continue;
            };
            if !NAME_PREFIXES.iter().any(|prefix| name.starts_with(prefix)) {
                continue;
            }
            // The system remembers devices it saw earlier. Only take one that
            // is advertising right now, or that is still connected to us.
            if properties.rssi.is_some() || peripheral.is_connected().await.unwrap_or(false) {
                // Scanning steals radio time from the connection.
                adapter.stop_scan().await.ok();
                return Ok(FoundCube { peripheral, name });
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Connects to `cube` and forwards everything it does to `events` until the
/// connection ends. `mac` overrides the address used for decryption, for
/// systems that do not expose the real one.
pub async fn run_session(
    adapter: &Adapter,
    cube: &Peripheral,
    mac: Option<[u8; 6]>,
    events: &mpsc::UnboundedSender<CubeEvent>,
    controls: &mut mpsc::UnboundedReceiver<Control>,
) -> Result<SessionEnd, Error> {
    cube.connect_with_timeout(CONNECT_TIMEOUT).await?;
    let result = stream(adapter, cube, mac, events, controls).await;
    cube.disconnect().await.ok();
    result
}

async fn stream(
    adapter: &Adapter,
    cube: &Peripheral,
    mac: Option<[u8; 6]>,
    events: &mpsc::UnboundedSender<CubeEvent>,
    controls: &mut mpsc::UnboundedReceiver<Control>,
) -> Result<SessionEnd, Error> {
    cube.discover_services().await?;
    let characteristics = cube.characteristics();
    let find = |uuid| characteristics.iter().find(|c| c.uuid == uuid && c.service_uuid == SERVICE);
    let (Some(state_char), Some(command_char)) = (find(STATE_CHAR), find(COMMAND_CHAR)) else {
        let services: Vec<String> = cube.services().iter().map(|s| s.uuid.to_string()).collect();
        return Err(format!(
            "this cube does not speak the GAN Gen4 protocol (its services: {})",
            services.join(", ")
        )
        .into());
    };
    let crypter = std::sync::Arc::new(Crypter::new(mac.unwrap_or(cube.address().into_inner())));

    let mut central_events = adapter.events().await?;
    let mut notifications = cube.notifications().await?;
    cube.subscribe(state_char).await?;

    // Writes wait for the cube's acknowledgement, so they get their own task:
    // the notification stream drops packets if it is not read promptly.
    let (commands, mut queued) = mpsc::unbounded_channel::<Command>();
    let writer = {
        let (cube, crypter, command_char) = (cube.clone(), crypter.clone(), command_char.clone());
        let write_type = if command_char.properties.contains(CharPropFlags::WRITE) {
            WriteType::WithResponse
        } else {
            WriteType::WithoutResponse
        };
        tokio::spawn(async move {
            while let Some(mut command) = queued.recv().await {
                crypter.encrypt(&mut command);
                // A failed write needs no handling: the tracker asks again.
                cube.write(&command_char, &command, write_type).await.ok();
            }
        })
    };
    for command in [packet::REQUEST_HARDWARE, packet::REQUEST_FACELETS, packet::REQUEST_BATTERY] {
        commands.send(command).ok();
    }

    let started = Instant::now();
    let mut tracker = Tracker::new();
    let mut out = Output::default();
    let end = loop {
        tokio::select! {
            notification = tokio::time::timeout(SILENCE_TIMEOUT, notifications.next()) => {
                let mut data = match notification {
                    Ok(Some(n)) if n.uuid == STATE_CHAR => n.value,
                    Ok(Some(_)) => continue,
                    Ok(None) => break SessionEnd::Disconnected,
                    Err(_) => break SessionEnd::WentSilent,
                };
                let now = started.elapsed();
                crypter.decrypt(&mut data);
                out.clear();
                tracker.handle(&data, now, &mut out);
                if out.events.drain(..).any(|event| events.send(event).is_err()) {
                    break SessionEnd::ReceiverGone;
                }
                for command in out.commands.drain(..) {
                    commands.send(command).ok();
                }
                if out.disconnecting {
                    break SessionEnd::ClosedByCube;
                }
                if tracker.state().is_none() && now > SYNC_TIMEOUT {
                    writer.abort();
                    return Err("connected, but the cube's data does not decode. \
                                The address used for decryption is probably wrong; pass the real one with --mac".into());
                }
            }
            Some(control) = controls.recv() => match control {
                Control::SetHome => tracker.set_home(),
            },
            event = central_events.next() => match event {
                Some(CentralEvent::DeviceDisconnected(id)) if id == cube.id() => break SessionEnd::Disconnected,
                Some(_) => {}
                None => break SessionEnd::Disconnected,
            },
        }
    };
    writer.abort();
    Ok(end)
}
