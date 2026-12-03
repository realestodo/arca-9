fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.is_empty() || args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", collab_debugger::stress_usage());
        return;
    }

    match collab_debugger::parse_stress_args(args).and_then(collab_debugger::run_stress) {
        Ok(report) => println!("{}", report.summary()),
        Err(error) => {
            eprintln!("{error}");
            eprintln!("{}", collab_debugger::stress_usage());
            std::process::exit(1);
        }
    }
}
