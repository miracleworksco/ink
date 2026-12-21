//! ink-core's integration tests, built as one binary: each file is a module, so a test is named `file::test`
//! (`cargo test -p ink-core --test core layers::`).

mod code;
mod layers;
mod multi_tape;
