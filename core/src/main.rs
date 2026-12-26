//! Program `denlab`: command line, service and the drivers it contains.
//!
//! @relation(ARCH-001, ARCH-002, ARCH-013, scope=file)

fn main() -> std::process::ExitCode {
    denlab_core::cli::main()
}
