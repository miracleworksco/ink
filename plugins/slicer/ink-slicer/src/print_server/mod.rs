//! Local print management: the `ink print` client and the server it talks to.
//!
//! The client needs only the standard library and is always built. The server
//! (`ink-slicer print-server`) and the bridge for other programs (`ink-slicer print-bridge`)
//! need TLS and SQLite. Enable both commands with the `print-server` feature.

pub mod client;
#[cfg(unix)]
mod http;

#[cfg(all(unix, feature = "print-server"))]
mod service;
#[cfg(all(unix, feature = "print-server"))]
pub use service::*;

/// `ink-slicer print-server ARGS`: run the server in the foreground. Returns the exit code.
pub fn serve(args: &[String]) -> i32 {
    #[cfg(all(unix, feature = "print-server"))]
    return server::main(args);
    #[cfg(not(all(unix, feature = "print-server")))]
    return left_out(args);
}

/// `ink-slicer print-bridge`: drive printers for another program. Returns the exit code.
pub fn bridge(args: &[String]) -> i32 {
    #[cfg(all(unix, feature = "print-server"))]
    return bridge::main(args);
    #[cfg(not(all(unix, feature = "print-server")))]
    return left_out(args);
}

#[cfg(not(all(unix, feature = "print-server")))]
fn left_out(_args: &[String]) -> i32 {
    eprintln!("this program was built without the print server. Build ink-slicer with --features print-server on Linux or macOS");
    2
}
