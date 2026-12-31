use std::process::ExitCode;

fn main() -> ExitCode {
    // first of all, before any thread exists (FT-1913)
    recognizer::alloc::keep_memory_small();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // the service lives long: give freed memory back now and then
    if args.iter().any(|a| a == "run") {
        recognizer::alloc::trim_periodically();
    }
    flynnosd::commands::main(&args)
}
