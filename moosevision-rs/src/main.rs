//! moosevision: sort trail-camera photos into moose-identifier-style event folders.
//!
//! A single-binary port of the Python tool's `sort` and `doctor` commands. It loads the
//! same exported ONNX models, writes the same label store and the same folder tree, and
//! reads every setting from flags or `MOOSEVISION_*` environment variables.

mod camtz;
mod config;
mod db;
mod doctor;
mod exiftime;
mod export;
mod gpu;
mod imaging;
mod labeler;
mod models;
mod output;
mod rules;
mod serve;
mod sort;
mod store;
mod xmp;

use std::process::ExitCode;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "moosevision", version, about = "Sort trail-camera photos into event folders by the animals in them")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Label photos and place them into <start>_<animals>/ event folders.
    Sort(config::SortArgs),
    /// Show the engine, GPU, models and link mode this machine will use, and time them.
    Doctor(config::DoctorArgs),
    /// Serve the API behind moose-review, the browser app for checking and correcting labels.
    Serve(serve::ServeArgs),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Sort(a) => sort::run(a),
        Command::Doctor(a) => doctor::run(a),
        Command::Serve(a) => serve::run(a),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::from(2)
        }
    }
}
