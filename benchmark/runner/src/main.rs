//! Runs the library on cases that `run.py` and `powerloss.py` prepare.

mod cases;
mod files;
mod powerloss;

use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["cases", folder, jobs] => cases::run(Path::new(folder), jobs.parse().expect("a number of jobs")),
        ["powerloss-work", folder, device] => powerloss::work(Path::new(folder), device),
        ["powerloss-check", folder, reached] => powerloss::check(Path::new(folder), reached),
        _ => {
            eprintln!("use run.py or powerloss.py");
            std::process::exit(2);
        }
    }
}
