//! Command-line tracker: connects to a GAN smart cube and prints every turn
//! and rotation. Useful for checking the tracking without the window.

use std::process::ExitCode;
use std::time::Duration;

use cube::ble::{self, Control, LinkEvent};
use cube::gan::crypto::parse_mac;
use cube::gan::{CubeEvent, MoveEvent, RotationEvent};
use cube::state::CubeState;
use tokio::sync::mpsc;

const USAGE: &str = "\
Usage: track [--mac AA:BB:CC:DD:EE:FF] [--gyro]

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

    let (controls, mut control_queue) = mpsc::unbounded_channel();
    // Enter sets the home orientation. A plain thread, so that a read blocked
    // on the terminal cannot hold up exit.
    let from_keyboard = controls.clone();
    std::thread::spawn(move || {
        for _line in std::io::stdin().lines().map_while(Result::ok) {
            if from_keyboard.send(Control::SetHome).is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        tokio::signal::ctrl_c().await.ok();
        controls.send(Control::Shutdown).ok();
    });

    let mut printer = Printer { show_gyro: options.gyro, ..Printer::default() };
    let result = ble::run(options.mac, &mut |event| printer.print(event), &mut control_queue).await;
    printer.summary();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

#[derive(Default)]
struct Printer {
    show_gyro: bool,
    moves: u32,
    recovered: u32,
    rotations: u32,
    resyncs: u32,
    gyro_samples: u64,
    previous_cube_ms: Option<u32>,
}

impl Printer {
    fn print(&mut self, event: LinkEvent) -> bool {
        match event {
            LinkEvent::Searching => eprintln!("Looking for a GAN cube - turn a face to wake it..."),
            LinkEvent::Connecting { name, address } => eprintln!("Found {name} ({address}), connecting..."),
            LinkEvent::Ended(Ok(end)) => eprintln!("Connection ended: {end:?}"),
            LinkEvent::Ended(Err(error)) => eprintln!("Connection failed: {error}"),
            LinkEvent::Cube(event) => self.print_cube(event),
        }
        true
    }

    fn print_cube(&mut self, event: CubeEvent) {
        let seconds = |host: Duration| host.as_secs_f64();
        match event {
            CubeEvent::Synced { state } => {
                self.previous_cube_ms = None;
                println!("tracking   {}", describe(&state));
            }
            CubeEvent::Move(event @ MoveEvent { mv, index, host, cube_ms, recovered, state, .. }) => {
                self.moves += 1;
                self.recovered += recovered as u32;
                let seen = event.seen();
                let by_centre = if seen == mv { String::new() } else { format!(" (cube's {mv})") };
                // Intervals come from the cube's clock, which is unaffected by Bluetooth delays.
                let gap = match (cube_ms, self.previous_cube_ms) {
                    (Some(now), Some(before)) => format!("+{}ms", u32::wrapping_sub(now, before)),
                    _ => String::new(),
                };
                self.previous_cube_ms = cube_ms;
                println!(
                    "{:>9.3}s  {seen:<2}  #{index:<4}  {gap:<9}{by_centre}{}{}",
                    seconds(host),
                    if recovered { " (recovered)" } else { "" },
                    if state.is_solved() { " SOLVED" } else { "" },
                );
            }
            CubeEvent::Resynced { state } => {
                self.resyncs += 1;
                self.previous_cube_ms = None;
                println!("LOST MOVES - tracking restarted from {}", describe(&state));
            }
            CubeEvent::Rotation(RotationEvent { rotation, host, orientation }) => {
                self.rotations += 1;
                println!(
                    "{:>9.3}s  {rotation:<2}  rotation: {} now on top, {} in front",
                    seconds(host),
                    orientation.top().letter(),
                    orientation.front().letter(),
                );
            }
            CubeEvent::OrientationHome => println!("home       this pose now counts as U on top, F in front"),
            CubeEvent::Gyro { host, quaternion: [x, y, z, w], velocity, .. } => {
                self.gyro_samples += 1;
                if self.show_gyro {
                    println!("{:>9.3}s  gyro  x={x:+.3} y={y:+.3} z={z:+.3} w={w:+.3}  {velocity:?}", seconds(host));
                }
            }
            CubeEvent::Battery(level) => println!("battery    {level}%"),
            CubeEvent::Hardware(field) => println!("hardware   {field:?}"),
        }
    }

    fn summary(&self) {
        println!(
            "\n{} moves ({} recovered after packet loss), {} rotations, {} resyncs, {} gyro samples",
            self.moves, self.recovered, self.rotations, self.resyncs, self.gyro_samples
        );
    }
}

fn describe(state: &CubeState) -> String {
    let note = if state.is_solved() { " (solved)" } else { "" };
    format!("{}{note}", state.facelets())
}
