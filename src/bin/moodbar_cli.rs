use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

use moodbar::pipeline::MoodbarPipeline;

#[derive(Parser)]
#[command(
    about = "Moodbar CLI",
    author,
    version,
    long_about = "Generate moodbar data to disk or visualize it directly in the terminal."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Save the moodbar pixel stream to a binary file
    Save {
        #[arg(short = 'o', long, help = "Output file path")]
        output: PathBuf,

        #[arg(help = "Input audio file")]
        input: PathBuf,

        #[arg(
            short,
            long,
            default_value_t = 1000,
            value_parser = clap::value_parser!(usize)
        )]
        width: usize,
    },
    /// Show a text-based moodbar preview directly in the terminal
    Show {
        #[arg(help = "Input audio file")]
        input: PathBuf,

        #[arg(
            short,
            long,
            default_value_t = 80,
            value_parser = clap::value_parser!(usize)
        )]
        width: usize,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse_from(default_subcommand("save"));

    match cli.command {
        Command::Save {
            output,
            input,
            width,
        } => run_save(&input, &output, width),
        Command::Show { input, width } => run_show(&input, width),
    }
}

/// If no known subcommand is present in argv, insert `default` as the first argument.
fn default_subcommand(default: &str) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let known = ["save", "show"];
    let has_subcommand = args.iter().skip(1).any(|a| {
        a.to_str().map(|s| known.contains(&s)).unwrap_or(false)
    });
    if !has_subcommand {
        args.insert(1, default.into());
    }
    args
}

fn run_save(input: &Path, output: &Path, width: usize) -> Result<()> {
    let data = render_mood(input, width)?;
    fs::write(output, data).with_context(|| format!("failed to write output to {:?}", output))?;
    Ok(())
}

fn run_show(input: &Path, width: usize) -> Result<()> {
    let data = load_mood(input, width)?;
    visualize_terminal(&data, width)?;
    Ok(())
}

fn render_mood(input: &Path, width: usize) -> Result<Vec<u8>> {
    MoodbarPipeline::from_path(input)
        .with_width(width)
        .render()
}

/// Carga datos de moodbar: lee el fichero directamente si es `.mood`,
/// o lo decodifica como audio en caso contrario.
fn load_mood(input: &Path, width: usize) -> Result<Vec<u8>> {
    if input.extension().and_then(|e| e.to_str()) == Some("mood") {
        let data = fs::read(input)
            .with_context(|| format!("failed to read mood file {:?}", input))?;
        if data.len() % 3 != 0 {
            anyhow::bail!(
                "{:?} does not look like a valid mood file ({} bytes is not a multiple of 3)",
                input,
                data.len()
            );
        }
        Ok(data)
    } else {
        render_mood(input, width)
    }
}

fn visualize_terminal(data: &[u8], columns: usize) -> Result<()> {
    let total_pixels = data.len() / 3;
    if total_pixels == 0 {
        return Ok(());
    }

    let rows = (total_pixels + columns - 1) / columns;
    let mut stdout = io::stdout();

    for row in 0..rows {
        for col in 0..columns {
            let idx = (row * columns + col) * 3;
            if idx + 2 >= data.len() {
                break;
            }
            let r = data[idx];
            let g = data[idx + 1];
            let b = data[idx + 2];
            write!(stdout, "\x1b[48;2;{r};{g};{b}m \x1b[0m")?;
        }
        writeln!(stdout)?;
    }

    stdout.flush()?;
    Ok(())
}
