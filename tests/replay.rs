//! Replays a Bluetooth session recorded from a real GAN 16 UI through the
//! whole pipeline (decrypt, decode, track) and compares the result with what
//! the reference JavaScript library decoded from the same packets.

use std::collections::BTreeSet;
use std::time::Duration;

use cube::gan::crypto::parse_mac;
use cube::gan::packet::{self, HardwareField};
use cube::gan::{Crypter, CubeEvent, Output, Tracker};
use cube::state::CubeState;
use serde_json::Value;

fn hex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

struct Replay {
    events: Vec<CubeEvent>,
    commands: Vec<packet::Command>,
    final_state: CubeState,
    /// What the reference library decoded, by event type.
    expected: Vec<Value>,
    crypter: Crypter,
    writes: BTreeSet<Vec<u8>>,
}

impl Replay {
    fn run() -> Self {
        let fixture: Value = serde_json::from_str(include_str!("fixtures/gan16ui_gen4.json")).unwrap();
        let crypter = Crypter::new(parse_mac(fixture["device"]["mac"].as_str().unwrap()).unwrap());
        let (mut tracker, mut out) = (Tracker::new(), Output::default());
        let (mut events, mut commands, mut writes) = (Vec::new(), Vec::new(), BTreeSet::new());

        for entry in fixture["traffic"].as_array().unwrap() {
            let data = || hex(entry["data"].as_str().unwrap());
            match entry["op"].as_str().unwrap() {
                "notify" => {
                    let mut data = data();
                    crypter.decrypt(&mut data);
                    out.clear();
                    tracker.handle(&data, Duration::from_millis(entry["t"].as_u64().unwrap()), &mut out);
                    events.append(&mut out.events);
                    commands.append(&mut out.commands);
                }
                "write" => drop(writes.insert(data())),
                _ => {}
            }
        }

        let expected = fixture["events"].as_array().unwrap().iter().map(|e| e["event"].clone()).collect();
        Replay { events, commands, final_state: *tracker.state().unwrap(), expected, crypter, writes }
    }

    fn expected(&self, kind: &str) -> Vec<&Value> {
        self.expected.iter().filter(|e| e["type"] == kind).collect()
    }
}

#[test]
fn moves_match_the_reference_decoding() {
    let replay = Replay::run();
    let moves: Vec<_> = replay.events.iter().filter_map(|e| match e {
        CubeEvent::Move(m) => Some(m),
        _ => None,
    }).collect();
    let expected = replay.expected("MOVE");

    assert_eq!(moves.len(), expected.len());
    assert_eq!(moves.len(), 8);
    assert!(moves.iter().map(|m| m.index).eq(1..=8));
    for (got, want) in moves.iter().zip(&expected) {
        assert_eq!(got.mv.to_string(), want["move"].as_str().unwrap());
        assert_eq!(got.serial as u64, want["serial"].as_u64().unwrap());
        assert_eq!(got.cube_ms.map(u64::from), want["cubeTimestamp"].as_u64());
        assert!(!got.recovered);
    }
}

#[test]
fn tracked_state_agrees_with_the_cube_throughout() {
    let replay = Replay::run();

    // Nothing was lost in the recording, so the tracker never had to ask for
    // history, and the cube's own state reports never contradicted it.
    assert!(replay.commands.is_empty());
    let synced = replay.events.iter().filter(|e| matches!(e, CubeEvent::Synced { .. })).count();
    assert_eq!(synced, 1);
    assert!(!replay.events.iter().any(|e| matches!(e, CubeEvent::Resynced { .. })));

    // The cube was handled a little during the recording but never turned
    // over, so no rotations, and every move reads the same either way.
    assert!(!replay.events.iter().any(|e| matches!(e, CubeEvent::Rotation(_))));
    let homes = replay.events.iter().filter(|e| matches!(e, CubeEvent::OrientationHome)).count();
    assert_eq!(homes, 1);
    assert!(replay.events.iter().all(|e| !matches!(e, CubeEvent::Move(m) if m.seen() != m.mv)));

    // Every state the cube reported is one the tracker passed through, and both end in the same place.
    let reported: Vec<&str> = replay.expected("FACELETS").iter().map(|e| e["facelets"].as_str().unwrap()).collect();
    let mut tracked = BTreeSet::new();
    for event in &replay.events {
        match event {
            CubeEvent::Synced { state } => drop(tracked.insert(state.facelets())),
            CubeEvent::Move(m) => drop(tracked.insert(m.state.facelets())),
            _ => {}
        }
    }
    assert!(reported.iter().any(|f| *f != CubeState::SOLVED.facelets()), "the recording includes a turned state");
    for facelets in &reported {
        assert!(tracked.contains(*facelets), "cube reported {facelets}, which was never tracked");
    }
    assert_eq!(replay.final_state.facelets(), *reported.last().unwrap());
}

#[test]
fn gyro_battery_and_hardware_match_the_reference_decoding() {
    let replay = Replay::run();

    let gyro: Vec<[f32; 4]> = replay.events.iter().filter_map(|e| match e {
        CubeEvent::Gyro { quaternion, .. } => Some(*quaternion),
        _ => None,
    }).collect();
    let expected = replay.expected("GYRO");
    assert!(expected.len() > 200);
    // The reference started logging a moment after the first packets arrived, so align on the end.
    assert!(gyro.len() >= expected.len());
    for (got, want) in gyro[gyro.len() - expected.len()..].iter().zip(&expected) {
        for (component, axis) in got.iter().zip(["x", "y", "z", "w"]) {
            let want = want["quaternion"][axis].as_f64().unwrap();
            assert!((*component as f64 - want).abs() < 1e-6, "{axis}: {component} vs {want}");
        }
    }

    let battery: Vec<u8> = replay.events.iter().filter_map(|e| match e {
        CubeEvent::Battery(level) => Some(*level),
        _ => None,
    }).collect();
    assert_eq!(battery, [100, 100]);

    let hardware: BTreeSet<String> = replay.events.iter().filter_map(|e| match e {
        CubeEvent::Hardware(field) => Some(format!("{field:?}")),
        _ => None,
    }).collect();
    let want = replay.expected("HARDWARE")[0];
    assert_eq!((want["hardwareName"].as_str(), want["productDate"].as_str()), (Some("GAN16ui"), Some("2026-01-09")));
    assert_eq!((want["softwareVersion"].as_str(), want["hardwareVersion"].as_str()), (Some("2.4"), Some("1.0")));
    let fields = [
        HardwareField::Name("GAN16ui".into()),
        HardwareField::ProductDate { year: 2026, month: 1, day: 9 },
        HardwareField::SoftwareVersion { major: 2, minor: 4 },
        HardwareField::HardwareVersion { major: 1, minor: 0 },
    ];
    assert_eq!(hardware, fields.iter().map(|f| format!("{f:?}")).collect());
}

#[test]
fn commands_encrypt_to_the_bytes_the_reference_sent() {
    let replay = Replay::run();
    let ours: BTreeSet<Vec<u8>> = [packet::REQUEST_FACELETS, packet::REQUEST_HARDWARE, packet::REQUEST_BATTERY]
        .into_iter()
        .map(|mut command| {
            replay.crypter.encrypt(&mut command);
            command.to_vec()
        })
        .collect();
    assert_eq!(ours, replay.writes);
}
