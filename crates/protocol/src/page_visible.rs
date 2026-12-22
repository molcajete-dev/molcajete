//! Page visibility, from molcajete-client to molcajeted: whether anybody can
//! see what the client draws.
//!
//! ```text
//! client -> server   page-visible,<0|1>;
//! ```
//!
//! - A client starts out visible and sends the instruction when its page is
//!   hidden (in the background, behind another tab) and when it is visible
//!   again. One that connects while its page is hidden says so once it is
//!   connected.
//! - The server may stop sending a screen nobody sees. A browser may also
//!   take the video decoder of a hidden page away, so a decoder that failed
//!   is worth starting again once the page is visible.
//! - There is no handshake. Stock guacd ignores an instruction it does not
//!   know, and the gateway passes it through unchanged.

use crate::InstructionBuilder;

/// Opcode of the instruction.
pub const OPCODE: &str = "page-visible";

/// The instruction, as a client sends it.
pub fn instruction(visible: bool) -> String {
    InstructionBuilder::new(OPCODE)
        .arg(i32::from(visible))
        .finish()
}

/// What the first argument says; `None` for anything but `0` and `1`.
pub fn parse(arg: &str) -> Option<bool> {
    match arg {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_all;

    #[test]
    fn an_instruction_says_whether_the_page_is_visible() {
        for visible in [false, true] {
            let parsed = parse_all(&instruction(visible)).unwrap();
            assert_eq!(parsed.len(), 1);
            assert_eq!(parsed[0].opcode, OPCODE);
            assert_eq!(parse(parsed[0].arg(0)), Some(visible));
        }
        assert_eq!(parse(""), None);
        assert_eq!(parse("2"), None);
    }
}
