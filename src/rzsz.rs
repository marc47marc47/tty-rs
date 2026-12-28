//! `rzsz`: built-in replacements for lrzsz's `rz` and `sz`.
//! Run as `rzsz rz` / `rzsz sz FILE…`, or copy this file to a host under the name `rz` or `sz`.
fn main() {
    let arguments: Vec<String> = std::env::args().collect();
    std::process::exit(serial_assistant_rust::lrzsz::main(&arguments));
}
