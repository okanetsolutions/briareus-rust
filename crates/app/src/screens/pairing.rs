//! Port of app/screen_pairing.c: the server address and the one-time token; Connect has the store pair, which puts
//! the token in Credential Manager.
//
// CONTRACT (app-foundation skeleton): `new` is fixed; the rest is the port's.

use super::{ScreenKind, ScreenRef, placeholder};

pub const KIND: ScreenKind = ScreenKind::Pairing;

/// C `pairing_screen_new`.
pub fn new() -> ScreenRef {
    placeholder(KIND, Some("pairing"))
}
