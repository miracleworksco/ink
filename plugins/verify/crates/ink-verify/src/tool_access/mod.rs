//! DFA tool access and serviceability, on exact geometry.
//!
//! - [`tools`]: analytic envelopes of standard workshop tools (hex L-key, screwdriver,
//!   socket and ratchet, open-end wrench, finger pinch) with metric presets.
//! - [`access`]: proves a tool can be put on a fastener and worked there (approach and
//!   swing arc), against the parts installed at that step of the build.
//! - [`service`]: finds the fewest parts to remove, and their order, to swap a part.
//!
//! Every answer rests on the zero-tunneling swept proofs of [`crate::swept`].

pub mod access;
pub mod service;
pub mod tools;

pub use access::{
    DEFAULT_INSERTION_LENGTH_MM, SwingDirection, ToolAccessRequest, ToolAccessResult, ToolAccessStage, check_tool_access, check_tool_access_batch, engagement_point_on_part,
    insertion_request_for_part,
};
pub use service::{ServiceAccessRequest, ServiceAccessResult, ServiceRemovalStep, check_service_access};
pub use tools::{FingerPinch, HexKeyArm, HexLKey, OpenEndWrench, Screwdriver, SocketRatchet, SquareDrive, ToolEnvelope, ToolSpec};
