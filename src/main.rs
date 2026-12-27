//! Live move tracker: connects to a GAN smart cube and prints every turn.

use std::pin::pin;
use std::process::ExitCode;
use std::time::Duration;

use btleplug::api::Peripheral as _;
use cube::ble;
use cube::gan::crypto::parse_mac;
use cube::gan::{CubeEvent, MoveEvent, RotationEvent};
use cube::state::CubeState;
use tokio::sync::mpsc;

const USAGE: &str = "\
Usage: cube [--mac AA:BB:CC:DD:EE:FF] [--gyro]

Connects to a GAN smart cube and prints every move and whole-cube rotation
as it happens. Turn a face to wake the cube; press Ctrl-C to stop.

Moves are shown as you would write them down, which depends on how the cube is
held. The cube cannot tell where you are sitting, so hold it white on top and
green towards you and press Enter to set that as the starting orientation.

  --mac ADDRESS   decrypt with this address instead of the one the system reports
  --gyro          also print orientation samples";

struct Options {
    mac: Option<[u8; 6]>,
    gyro: bool,
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options { mac: None, gyro: false };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--gyro" => options.gyro = true,
            "--mac" => {
                let value = args.next().ok_or("--mac needs an address")?;
                options.mac = Some(parse_mac(&value).ok_or(format!("not a MAC address: {value}"))?);
            }
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument: {other}\n\n{USAGE}")),
        }
    }
    Ok(options)
}

#[tokio::main]
async fn main() -> ExitCode {
    let options = match parse_args() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    match run(options).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(options: Options) -> Result<(), cube::Error> {
    let adapter = ble::default_adapter().await?;
    let (events, received) = mpsc::unbounded_channel();
    let printer = tokio::spawn(print_events(received, options.gyro));
    let mut ctrl_c = pin!(tokio::signal::ctrl_c());

    // Enter sets the home orientation. A plain thread, so that a read blocked
    // on the terminal cannot hold up exit.
    let (controls, mut control_queue) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for _line in std::io::stdin().lines().map_while(Result::ok) {
            if controls.send(ble::Control::SetHome).is_err() {
                break;
            }
        }
    });

    loop {
        eprintln!("Looking for a GAN cube - turn a face to wake it...");
        let found = tokio::select! {
            found = ble::find_cube(&adapter) => found?,
            _ = &mut ctrl_c => break,
        };
        eprintln!("Found {} ({}), connecting...", found.name, found.peripheral.address());
        tokio::select! {
            end = ble::run_session(&adapter, &found.peripheral, options.mac, &events, &mut control_queue) => match end {
                Ok(end) => eprintln!("Connection ended: {end:?}"),
                Err(error) => {
                    eprintln!("Connection failed: {error}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            },
            _ = &mut ctrl_c => {
                found.peripheral.disconnect().await.ok();
                break;
            }
        }
    }

    drop(events);
    printer.await?;
    Ok(())
}

async fn print_events(mut events: mpsc::UnboundedReceiver<CubeEvent>, show_gyro: bool) {
    let (mut moves, mut recovered, mut resyncs, mut rotations, mut gyro_samples) = (0u32, 0u32, 0u32, 0u32, 0u64);
    let mut previous_cube_ms = None;

    while let Some(event) = events.recv().await {
        match event {
            CubeEvent::Synced { state } => {
                previous_cube_ms = None;
                println!("tracking   {}", describe(&state));
            }
            CubeEvent::Move(event @ MoveEvent { mv, index, host, cube_ms, recovered: was_recovered, state, .. }) => {
                moves += 1;
                let seen = event.seen();
                let by_centre = if seen == mv { String::new() } else { format!(" (cube's {mv})") };
                recovered += was_recovered as u32;
                // Intervals come from the cube's clock, which is unaffected by Bluetooth delays.
                let gap = match (cube_ms, previous_cube_ms) {
                    (Some(now), Some(before)) => format!("+{}ms", u32::wrapping_sub(now, before)),
                    _ => String::new(),
                };
                previous_cube_ms = cube_ms;
                println!(
                    "{:>9.3}s  {seen:<2}  #{index:<4}  {gap:<9}{by_centre}{}{}",
                    host.as_secs_f64(),
                    if was_recovered { " (recovered)" } else { "" },
                    if state.is_solved() { " SOLVED" } else { "" },
                );
            }
            CubeEvent::Resynced { state } => {
                resyncs += 1;
                previous_cube_ms = None;
                println!("LOST MOVES - tracking restarted from {}", describe(&state));
            }
            CubeEvent::Rotation(RotationEvent { rotation, host, orientation }) => {
                rotations += 1;
                println!(
                    "{:>9.3}s  {rotation:<2}  rotation: {} now on top, {} in front",
                    host.as_secs_f64(),
                    orientation.top().letter(),
                    orientation.front().letter(),
                );
            }
            CubeEvent::OrientationHome => println!("home       this pose now counts as U on top, F in front"),
            CubeEvent::Gyro { host, quaternion: [x, y, z, w], velocity } => {
                gyro_samples += 1;
                if show_gyro {
                    println!("{:>9.3}s  gyro  x={x:+.3} y={y:+.3} z={z:+.3} w={w:+.3}  {velocity:?}", host.as_secs_f64());
                }
            }
            CubeEvent::Battery(level) => println!("battery    {level}%"),
            CubeEvent::Hardware(field) => println!("hardware   {field:?}"),
        }
    }

    println!(
        "\n{moves} moves ({recovered} recovered after packet loss), {rotations} rotations, {resyncs} resyncs, {gyro_samples} gyro samples"
    );
}

fn describe(state: &CubeState) -> String {
    let note = if state.is_solved() { " (solved)" } else { "" };
    format!("{}{note}", state.facelets())
}
