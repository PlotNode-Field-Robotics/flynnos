use std::process::ExitCode;

fn main() -> ExitCode {
    // first of all, before any thread exists (FT-1913)
    recognizer::alloc::keep_memory_small();
    let args: Vec<String> = std::env::args().skip(1).collect();
    flynnosd::commands::main(&args)
}
