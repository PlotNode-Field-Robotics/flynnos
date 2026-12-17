use std::process::ExitCode;

fn main() -> ExitCode {
    let mut all = std::env::args_os();
    let argv0 = all.next();
    let mut args: Vec<String> = all.map(|a| a.to_string_lossy().into_owned()).collect();
    // a link named `gem` is the same program: `gem bug` is `flynnos gem bug`
    if flynnos_config::gem_term::invoked_as_gem(argv0.as_deref()) {
        args.insert(0, "gem".to_string());
    }
    flynnos_config::cli::main(&args)
}
