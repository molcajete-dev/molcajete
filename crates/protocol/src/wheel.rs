//! Horizontal and high-resolution wheel scrolling, between molcajete-client
//! and molcajeted.
//!
//! ```text
//! server -> client   wheel,<0|1>;
//! client -> server   wheel,<x>,<y>,<dx>,<dy>;
//! ```
//!
//! - Standard Guacamole `mouse` instructions only carry discrete vertical
//!   scroll button clicks (`SCROLL_UP` / `SCROLL_DOWN`). When molcajeted
//!   announces `wheel,1;`, the client sends `wheel` instead so horizontal
//!   and sub-notch (trackpad, smooth wheel) movement reaches the remote
//!   host without quantization.
//! - `(x, y)` is the pointer position in display pixels. `(dx, dy)` are
//!   signed deltas in standard `WHEEL_DELTA` units ([`NOTCH`] = 120 per
//!   standard notch), clamped to `[-MAX_UNITS, MAX_UNITS]` per instruction.
//!   Signs match DOM `WheelEvent`: positive `dx` scrolls right, positive
//!   `dy` scrolls down.
//! - Stock guacd never sends `wheel,1;`, so clients fall back to standard
//!   `mouse` vertical scroll button clicks. The gateway passes `wheel`
//!   through unchanged and omits it from recordings.

use crate::InstructionBuilder;

/// Opcode of the instruction.
pub const OPCODE: &str = "wheel";

/// Rotation units of one standard mouse wheel notch (`WHEEL_DELTA` on Windows).
pub const NOTCH: i32 = 120;

/// Maximum absolute delta allowed per axis in one `wheel` instruction (10 notches).
pub const MAX_UNITS: i32 = 1200;

/// The capability announcement, as molcajeted sends it.
pub fn announce(supported: bool) -> String {
    InstructionBuilder::new(OPCODE)
        .arg(i32::from(supported))
        .finish()
}

/// Parses the first argument of a server `wheel` announcement; `None` for
/// anything other than `0` and `1`.
pub fn parse_announce(arg: &str) -> Option<bool> {
    match arg {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

/// A client wheel event in display pixels and signed `WHEEL_DELTA` units.
pub fn instruction(x: i32, y: i32, dx: i32, dy: i32) -> String {
    InstructionBuilder::new(OPCODE)
        .arg(x)
        .arg(y)
        .arg(dx)
        .arg(dy)
        .finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_all;

    #[test]
    fn announces_and_parses_support() {
        for supported in [false, true] {
            let parsed = parse_all(&announce(supported)).unwrap();
            assert_eq!(parsed.len(), 1);
            assert_eq!(parsed[0].opcode, OPCODE);
            assert_eq!(parse_announce(parsed[0].arg(0)), Some(supported));
        }
        assert_eq!(parse_announce(""), None);
        assert_eq!(parse_announce("2"), None);
    }

    #[test]
    fn encodes_signed_wheel_instruction() {
        let encoded = instruction(120, 240, -33, 120);
        assert_eq!(encoded, "5.wheel,3.120,3.240,3.-33,3.120;");
        let parsed = parse_all(&encoded).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].opcode, OPCODE);
        assert_eq!(parsed[0].args, ["120", "240", "-33", "120"]);
    }
}
