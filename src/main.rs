//! The app: a window showing the cube as it is turned and held.

mod app;

use std::path::PathBuf;
use std::process::ExitCode;

use cube::gan::crypto::parse_mac;
use eframe::egui;

const USAGE: &str = "\
Usage: cube [--mac AA:BB:CC:DD:EE:FF] [--screenshot FILE.png]

Opens a window that mirrors a GAN smart cube: every turn, and how it is held.
Turn a face to wake the cube.

  --mac ADDRESS       decrypt with this address instead of the one the system reports
  --screenshot FILE   save a picture of the window eight seconds after start-up, then quit
                      (for checking the interface without looking at the screen)";

pub struct Options {
    pub mac: Option<[u8; 6]>,
    pub screenshot: Option<PathBuf>,
}

fn parse_args() -> Result<Options, String> {
    let mut options = Options { mac: None, screenshot: None };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--mac" => {
                let value = args.next().ok_or("--mac needs an address")?;
                options.mac = Some(parse_mac(&value).ok_or(format!("not a MAC address: {value}"))?);
            }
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
    let window = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Cube")
            .with_app_id("cube")
            .with_inner_size([900.0, 720.0])
            .with_min_inner_size([360.0, 320.0]),
        ..Default::default()
    };
    match eframe::run_native("Cube", window, Box::new(move |context| Ok(Box::new(app::App::new(context, options)?)))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
