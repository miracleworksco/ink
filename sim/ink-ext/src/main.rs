fn main() {
    // SAFETY: the process's first thread, before it starts another
    unsafe { ink_ext::flow::lavapipe_threads() };
    ink_cli::main(ink_ext::registry(), ink_ext::SPEC, concat!("ink-ext ", env!("CARGO_PKG_VERSION")), Some(ink_ext::solvers))
}
