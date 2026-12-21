//! ink-io's integration tests, built as one binary: each file is a module, so a test is named `file::test`
//! (`cargo test -p ink-io --test io saddle::`).

mod brief_motion;
mod common;
mod mirrored_motion;
mod paint_seam_closed;
mod saddle;
mod three_mf_repair;
