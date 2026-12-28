//! The app: a window with a scramble to follow, a solve timer, the cube as
//! it is turned and held, and the solves so far, each with a replay.

mod algorithms;
mod app;

use std::path::PathBuf;
use std::process::ExitCode;

use cube::gan::crypto::parse_mac;
use eframe::egui;

const USAGE: &str = "\
Usage: cube [--mac AA:BB:CC:DD:EE:FF] [--data FILE.db] [--screenshot FILE.png]

Opens a window with a scramble, a timer, and a picture that mirrors a GAN
smart cube: every turn, and how it is held. Turn a face to wake the cube.

  Space   hold until the timer turns green, let go to start; any key stops it
  N       another scramble
  H       set home: tells the cube it is held white on top, green towards you

Click a time in the list to look into that solve: its scramble, solution and
analysis open on the right, and the cube in the middle replays it. Click a
stage or a turn there, or the bar under the cube, to go to that moment.

  Left, Right   one step back, one step on
  Home          back to the start of the replay
  Escape        back to the timer; so does starting the next solve

With a cube connected, the scramble shows how far along it the cube is and how
to take back a wrong turn, and 15 seconds of inspection start by themselves
when the scramble is done. Starting late, turning before the start, stopping
before the cube is solved or turning it just after are recorded as +2 or DNF.

Solves are kept in sessions, with their scrambles and every turn the cube
reported, in an SQLite file: ~/.local/share/cube/solves.db unless --data says
otherwise.

  --mac ADDRESS       decrypt with this address instead of the one the system reports
  --data FILE         keep solves in this file, which is made if it is not there
  --screenshot FILE   save a picture of the window eight seconds after start-up, then quit
                      (for checking the interface without looking at the screen)";

pub struct Options {
    pub mac: Option<[u8; 6]>,
    pub screenshot: Option<PathBuf>,
    /// The file of solves, if not the usual one.
    pub data: Option<PathBuf>,
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options { mac: None, screenshot: None, data: None };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mac" => {
                let value = args.next().ok_or("--mac needs an address")?;
                options.mac = Some(parse_mac(&value).ok_or(format!("not a MAC address: {value}"))?);
            }
            "--data" => options.data = Some(args.next().ok_or("--data needs a file name")?.into()),
            "--screenshot" => options.screenshot = Some(args.next().ok_or("--screenshot needs a file name")?.into()),
            "-h" | "--help" => return Err(USAGE.into()),
            other => return Err(format!("unknown argument: {other}\n\n{USAGE}")),
        }
    }
    Ok(options)
}

fn main() -> ExitCode {
    let options = match parse_args() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    let mut window = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Cube")
            .with_app_id("cube")
            .with_inner_size([1280.0, 780.0])
            .with_min_inner_size([640.0, 480.0]),
        ..Default::default()
    };
    // Do not wait for the monitor before starting each frame: a key press is
    // timed when its frame starts, and waiting would add up to a whole refresh
    // (17 ms at 60 Hz) to both ends of every solve. The app paces itself.
    window.wgpu_options.surface.present_mode = eframe::egui_wgpu::wgpu::PresentMode::AutoNoVsync;
    match eframe::run_native("Cube", window, Box::new(move |context| Ok(Box::new(app::App::new(context, options)?)))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
