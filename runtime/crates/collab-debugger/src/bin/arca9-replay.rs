use std::path::PathBuf;

fn main() {
    let root = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("arca9-replay-{}", std::process::id()))
        });

    match collab_debugger::run_hackathon_replay(&root) {
        Ok(report) => println!("{}", report.summary()),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
}
