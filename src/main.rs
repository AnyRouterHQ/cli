fn main() {
    // The only work before argument parsing: one panic::set_hook.
    #[cfg(feature = "native")]
    anyr_cli::crash::install();
    // Rust ignores SIGPIPE by default, so printing to a closed pipe
    // (`anyr ... | head`) panics. Restore the default so we exit quietly.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    // `std::env::args` panics on an argument that is not UTF-8.
    let args: Result<Vec<String>, _> = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect();
    let code = match args {
        Ok(args) => anyr_cli::run(args, anyr_cli::env_vars().collect()),
        Err(arg) => {
            anyr_cli::out::complain(format_args!(
                "error: the argument {arg:?} is not valid UTF-8\n"
            ));
            anyr_cli::exit::USAGE
        }
    };
    // `exit` drops what is still buffered, and any error writing it.
    let _ = std::io::Write::flush(&mut anyr_cli::out::Stdout);
    std::process::exit(code);
}
