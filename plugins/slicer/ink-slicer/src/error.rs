use std::fmt;

/// Typed errors returned by the direct-SDF slicer.
#[derive(Clone, Debug, PartialEq)]
pub enum SlicerError {
    /// Failed to read or compile an `.ink` source file or string.
    InkLoad(String),
    /// Invalid or physically hostile machine, material, or slice configuration.
    InvalidConfig(String),
    /// The SDF is empty, unbounded, non-finite, or degenerate (zero height/area).
    InvalidGeometry(String),
    /// The part exceeds the machine build volume: `part` names it when it has a name.
    ExceedsBuildVolume {
        part: Option<String>,
        part_mm: [f64; 3],
        bed_mm: [f64; 3],
    },
    /// Internal slicing or contour extraction failure.
    SlicingFailed(String),
    /// G-code parsing or independent verification failure.
    VerificationFailed(String),
    /// File I/O error (CLI / serialization).
    Io(String),
}

impl fmt::Display for SlicerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SlicerError::InkLoad(msg) => write!(f, "ink load error: {msg}"),
            SlicerError::InvalidConfig(msg) => write!(f, "invalid configuration: {msg}"),
            SlicerError::InvalidGeometry(msg) => write!(f, "invalid geometry: {msg}"),
            SlicerError::ExceedsBuildVolume {
                part,
                part_mm,
                bed_mm,
            } => write!(
                f,
                "part {}dimensions ({:.2} x {:.2} x {:.2} mm) exceed build volume ({:.2} x {:.2} x {:.2} mm)",
                part.as_ref().map_or(String::new(), |n| format!("'{n}' ")),
                part_mm[0],
                part_mm[1],
                part_mm[2],
                bed_mm[0],
                bed_mm[1],
                bed_mm[2]
            ),
            SlicerError::SlicingFailed(msg) => write!(f, "slicing failed: {msg}"),
            SlicerError::VerificationFailed(msg) => write!(f, "verification failed: {msg}"),
            SlicerError::Io(msg) => write!(f, "I/O error: {msg}"),
        }
    }
}

impl std::error::Error for SlicerError {}

pub type Result<T> = std::result::Result<T, SlicerError>;
