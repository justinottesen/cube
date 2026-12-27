//! Decoding of decrypted Gen4 packets, and the commands the cube accepts.

use crate::moves::{Face, Move};
use crate::state::CubeState;

/// Every command is a 20-byte packet, zero padded.
pub type Command = [u8; 20];

pub const REQUEST_FACELETS: Command = command(&[0xDD, 0x04, 0x00, 0xED, 0x00, 0x00]);
pub const REQUEST_HARDWARE: Command = command(&[0xDF, 0x03, 0x00, 0x00, 0x00]);
pub const REQUEST_BATTERY: Command = command(&[0xDD, 0x04, 0x00, 0xEF, 0x00, 0x00]);

/// Asks for `count` past moves, newest first, starting at serial `start`.
///
/// The firmware answers properly only for an odd `start` and an even `count`,
/// and returns zeroes for anything past serial 0, so callers must keep
/// `count <= start + 1`.
pub const fn request_history(start: u8, count: u8) -> Command {
    command(&[0xD1, 0x04, start, 0x00, count, 0x00])
}

const fn command(prefix: &[u8]) -> Command {
    let mut out = [0u8; 20];
    let mut i = 0;
    while i < prefix.len() {
        out[i] = prefix[i];
        i += 1;
    }
    out
}

/// Bit patterns the cube uses for each face (URFDLB order) in live moves and
/// in move history.
const LIVE_FACE_BITS: [u8; 6] = [2, 32, 8, 1, 16, 4];
const HISTORY_FACE_CODES: [u8; 6] = [1, 5, 3, 0, 4, 2];

#[derive(Clone, Debug, PartialEq)]
pub enum Packet {
    /// A face was turned. `serial` counts moves modulo 256; `cube_ms` is the
    /// cube's own millisecond clock.
    Move { mv: Move, serial: u8, cube_ms: u32 },
    /// The whole cube state as of move `serial`. Sent about once a second and on request.
    Facelets { serial: u8, state: CubeState },
    /// One entry of a move-history reply.
    HistoryMove { mv: Move, serial: u8 },
    /// Orientation as an (x, y, z, w) quaternion, plus coarse angular velocity.
    Gyro { quaternion: [f32; 4], velocity: [i8; 3] },
    /// Charge in percent.
    Battery(u8),
    Hardware(HardwareField),
    /// The cube is about to drop the connection.
    Disconnect,
    /// A packet type this decoder has no use for, or could not make sense of.
    Other(u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HardwareField {
    Name(String),
    ProductDate { year: u16, month: u8, day: u8 },
    SoftwareVersion { major: u8, minor: u8 },
    HardwareVersion { major: u8, minor: u8 },
}

/// Decodes one decrypted packet, calling `emit` for everything in it. A packet
/// can hold two moves, and a history reply holds many.
pub fn decode(msg: &[u8], mut emit: impl FnMut(Packet)) {
    if msg.len() < 16 {
        return;
    }
    let (kind, len) = (msg[0], msg[1] as usize);
    match kind {
        0x01 => {
            let mut any = false;
            for chunk in msg.as_chunks::<9>().0 {
                let face = LIVE_FACE_BITS.iter().position(|&b| b == chunk[8] & 0x3F);
                let (0x01, Some(face)) = (chunk[0], face) else {
                    break;
                };
                any = true;
                emit(Packet::Move {
                    mv: Move::new(Face::ALL[face], chunk[8] >> 6 == 1),
                    serial: chunk[6],
                    cube_ms: u32::from_le_bytes([chunk[2], chunk[3], chunk[4], chunk[5]]),
                });
            }
            if !any {
                emit(Packet::Other(kind));
            }
        }
        0xED => match decode_state(msg) {
            Some(state) => emit(Packet::Facelets { serial: msg[2], state }),
            None => emit(Packet::Other(kind)),
        },
        0xD1 => {
            let start = msg[2];
            let count = (len.saturating_sub(1) * 2).min((msg.len() - 3) * 2);
            for i in 0..count {
                let nibble = bits(msg, 24 + 4 * i, 4) as u8;
                if let Some(face) = HISTORY_FACE_CODES.iter().position(|&c| c == nibble >> 1) {
                    emit(Packet::HistoryMove {
                        mv: Move::new(Face::ALL[face], nibble & 1 == 1),
                        serial: start.wrapping_sub(i as u8),
                    });
                }
            }
        }
        0xEC => {
            // Sign-magnitude values: the top bit is the sign.
            let component = |i: usize| {
                let raw = u16::from_be_bytes([msg[2 + 2 * i], msg[3 + 2 * i]]);
                let magnitude = (raw & 0x7FFF) as f32 / 0x7FFF as f32;
                if raw >> 15 == 1 { -magnitude } else { magnitude }
            };
            let speed = |i: usize| {
                let raw = bits(msg, 80 + 4 * i, 4) as i8;
                if raw >> 3 == 1 { -(raw & 7) } else { raw & 7 }
            };
            emit(Packet::Gyro {
                quaternion: [component(1), component(2), component(3), component(0)],
                velocity: [speed(0), speed(1), speed(2)],
            });
        }
        0xEF if 1 + len < msg.len() => emit(Packet::Battery(msg[1 + len].min(100))),
        0xFC => {
            let end = (2 + len).clamp(3, msg.len());
            let name = msg[3..end].iter().map(|&b| b as char).collect();
            emit(Packet::Hardware(HardwareField::Name(name)));
        }
        0xFA => emit(Packet::Hardware(HardwareField::ProductDate {
            year: u16::from_le_bytes([msg[3], msg[4]]),
            month: msg[5],
            day: msg[6],
        })),
        0xFD => emit(Packet::Hardware(HardwareField::SoftwareVersion {
            major: msg[3] >> 4,
            minor: msg[3] & 0xF,
        })),
        0xFE => emit(Packet::Hardware(HardwareField::HardwareVersion {
            major: msg[3] >> 4,
            minor: msg[3] & 0xF,
        })),
        0xEA => emit(Packet::Disconnect),
        _ => emit(Packet::Other(kind)),
    }
}

/// The cube sends 7 of 8 corners and 11 of 12 edges; the last of each follows
/// from the others.
fn decode_state(msg: &[u8]) -> Option<CubeState> {
    let mut state = CubeState::SOLVED;
    for i in 0..7 {
        state.cp[i] = bits(msg, 32 + 3 * i, 3) as u8;
        state.co[i] = bits(msg, 53 + 2 * i, 2) as u8;
    }
    for i in 0..11 {
        state.ep[i] = bits(msg, 69 + 4 * i, 4) as u8;
        state.eo[i] = bits(msg, 113 + i, 1) as u8;
    }
    let sum = |values: &[u8]| values.iter().map(|&v| v as u32).sum::<u32>();
    state.cp[7] = 28u32.checked_sub(sum(&state.cp[..7]))? as u8;
    state.ep[11] = 66u32.checked_sub(sum(&state.ep[..11]))? as u8;
    state.co[7] = ((3 - sum(&state.co[..7]) % 3) % 3) as u8;
    state.eo[11] = (sum(&state.eo[..11]) % 2) as u8;
    state.is_valid().then_some(state)
}

/// Reads `len` (at most 16) bits starting `start` bits into `msg`, most significant first.
fn bits(msg: &[u8], start: usize, len: usize) -> u32 {
    (start..start + len).fold(0, |acc, bit| {
        acc << 1 | (msg[bit / 8] >> (7 - bit % 8) & 1) as u32
    })
}

/// Packet builders, the inverse of [`decode`]. Real hardware is the only true
/// reference for these layouts, so they are for tests only.
#[cfg(test)]
pub(crate) mod encode {
    use super::*;

    fn set_bits(msg: &mut [u8], start: usize, len: usize, value: u32) {
        for i in 0..len {
            let bit = start + i;
            if value >> (len - 1 - i) & 1 == 1 {
                msg[bit / 8] |= 1 << (7 - bit % 8);
            }
        }
    }

    pub fn moves(moves: &[(Move, u8, u32)]) -> [u8; 20] {
        let mut msg = [0u8; 20];
        for (i, &(mv, serial, cube_ms)) in moves.iter().enumerate() {
            let chunk = &mut msg[9 * i..9 * i + 9];
            chunk[0] = 0x01;
            chunk[2..6].copy_from_slice(&cube_ms.to_le_bytes());
            chunk[6] = serial;
            chunk[8] = (mv.prime as u8) << 6 | LIVE_FACE_BITS[mv.face as usize];
        }
        msg
    }

    pub fn facelets(serial: u8, state: &CubeState) -> [u8; 20] {
        let mut msg = [0u8; 20];
        msg[0] = 0xED;
        msg[2] = serial;
        for i in 0..7 {
            set_bits(&mut msg, 32 + 3 * i, 3, state.cp[i] as u32);
            set_bits(&mut msg, 53 + 2 * i, 2, state.co[i] as u32);
        }
        for i in 0..11 {
            set_bits(&mut msg, 69 + 4 * i, 4, state.ep[i] as u32);
            set_bits(&mut msg, 113 + i, 1, state.eo[i] as u32);
        }
        msg
    }

    /// `moves` are newest first, beginning with serial `start`. Replies are
    /// byte aligned, so an odd number of moves gains a zero entry, which reads
    /// back as a `D` turn, just as it does from the cube.
    pub fn history(start: u8, moves: &[Move]) -> [u8; 20] {
        let mut msg = [0u8; 20];
        msg[0] = 0xD1;
        msg[1] = (moves.len().div_ceil(2) + 1) as u8;
        msg[2] = start;
        for (i, mv) in moves.iter().enumerate() {
            let nibble = HISTORY_FACE_CODES[mv.face as usize] << 1 | mv.prime as u8;
            set_bits(&mut msg, 24 + 4 * i, 4, nibble as u32);
        }
        msg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(msg: &[u8]) -> Vec<Packet> {
        let mut out = Vec::new();
        decode(msg, |p| out.push(p));
        out
    }

    #[test]
    fn state_survives_an_encode_decode_round_trip() {
        let mut state = CubeState::SOLVED;
        for (i, face) in Face::ALL.into_iter().cycle().take(40).enumerate() {
            state.apply(Move::new(face, i % 3 == 0));
            assert_eq!(
                decoded(&encode::facelets(i as u8, &state)),
                [Packet::Facelets { serial: i as u8, state }]
            );
        }
    }

    #[test]
    fn two_moves_can_share_a_packet() {
        let (u, r) = (Move::new(Face::U, false), Move::new(Face::R, true));
        assert_eq!(
            decoded(&encode::moves(&[(u, 7, 1000), (r, 8, 1100)])),
            [
                Packet::Move { mv: u, serial: 7, cube_ms: 1000 },
                Packet::Move { mv: r, serial: 8, cube_ms: 1100 },
            ]
        );
    }

    #[test]
    fn garbage_does_not_decode_as_a_cube_state() {
        let mut msg = [0xFFu8; 20];
        msg[0] = 0xED;
        assert_eq!(decoded(&msg), [Packet::Other(0xED)]);
    }
}
