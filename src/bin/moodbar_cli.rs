use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand, ValueEnum};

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

        #[arg(short, long, default_value = "raw")]
        style: Style,
    },
}

// Amarok-inspired visualisation styles.
// From the original:
// switch (style) {
//     case Style_Angry:
//       properties = StyleProperties(samples / 360 * 9, 45, -45, 200, 100);
//       break;
//     case Style_Frozen:
//       properties = StyleProperties(samples / 360 * 1, 140, 160, 50, 100);
//       break;
//     case Style_Happy:
//       properties = StyleProperties(samples / 360 * 2, 0, 359, 150, 250);
//       break;
//     case Style_Normal:
//       properties = StyleProperties(samples / 360 * 3, 0, 359, 100, 100);
//       break;
#[derive(Clone, ValueEnum)]
enum Style {
    Raw,
    Normal,
    Angry,
    Frozen,
    Happy,
}

struct StyleProps {
    cycles: f64,
    hue_start: f64,
    hue_end: f64,
    sat: f64,
    val: f64,
}

impl Style {
    fn props(&self) -> Option<StyleProps> {
        match self {
            Style::Raw => None,
            Style::Normal => Some(StyleProps {
                cycles: 3.0,
                hue_start: 0.0,
                hue_end: 359.0,
                sat: 100.0,
                val: 100.0,
            }),
            Style::Angry => Some(StyleProps {
                cycles: 9.0,
                hue_start: 45.0,
                hue_end: -45.0,
                sat: 200.0,
                val: 100.0,
            }),
            Style::Frozen => Some(StyleProps {
                cycles: 1.0,
                hue_start: 140.0,
                hue_end: 160.0,
                sat: 50.0,
                val: 100.0,
            }),
            Style::Happy => Some(StyleProps {
                cycles: 2.0,
                hue_start: 0.0,
                hue_end: 359.0,
                sat: 150.0,
                val: 250.0,
            }),
        }
    }

    fn apply(&self, r: u8, g: u8, b: u8, x: usize, total: usize) -> (u8, u8, u8) {
        let props = match self.props() {
            None => return (r, g, b),
            Some(p) => p,
        };

        let energy = ((r as f64).powi(2) + (g as f64).powi(2) + (b as f64).powi(2)).sqrt()
            / (3.0_f64 * 255.0_f64.powi(2)).sqrt();

        let t = (x as f64 / total as f64 * props.cycles).fract();
        let hue = props.hue_start + t * (props.hue_end - props.hue_start);

        let sat = props.sat / 255.0;
        let val = (energy * props.val / 255.0 * 2.55).clamp(0.0, 1.0);

        hsv_to_rgb(hue, sat, val)
    }
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        ((r + m) * 255.0).round() as u8,
        ((g + m) * 255.0).round() as u8,
        ((b + m) * 255.0).round() as u8,
    )
}

fn main() -> Result<()> {
    let cli = Cli::parse_from(default_subcommand("save"));

    match cli.command {
        Command::Save {
            output,
            input,
            width,
        } => run_save(&input, &output, width),
        Command::Show {
            input,
            width,
            style,
        } => run_show(&input, width, &style),
    }
}

/// If no known subcommand is present in argv, insert `default` as the first argument.
fn default_subcommand(default: &str) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let known = ["save", "show"];
    let has_subcommand = args
        .iter()
        .skip(1)
        .any(|a| a.to_str().map(|s| known.contains(&s)).unwrap_or(false));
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

fn run_show(input: &Path, width: usize, style: &Style) -> Result<()> {
    let data = load_mood(input, width)?;
    visualize_terminal(&data, width, style)?;
    Ok(())
}

fn render_mood(input: &Path, width: usize) -> Result<Vec<u8>> {
    MoodbarPipeline::from_path(input).with_width(width).render()
}

/// Carga datos de moodbar: lee el fichero directamente si es `.mood`,
/// o lo decodifica como audio en caso contrario.
fn load_mood(input: &Path, width: usize) -> Result<Vec<u8>> {
    if input.extension().and_then(|e| e.to_str()) == Some("mood") {
        let data =
            fs::read(input).with_context(|| format!("failed to read mood file {:?}", input))?;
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

fn visualize_terminal(data: &[u8], columns: usize, style: &Style) -> Result<()> {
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
            let (r, g, b) = style.apply(
                data[idx],
                data[idx + 1],
                data[idx + 2],
                idx / 3,
                total_pixels,
            );
            write!(stdout, "\x1b[48;2;{r};{g};{b}m \x1b[0m")?;
        }
        writeln!(stdout)?;
    }

    stdout.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_pure_red() {
        assert_eq!(hsv_to_rgb(0.0, 1.0, 1.0), (255, 0, 0));
    }

    #[test]
    fn hsv_pure_green() {
        assert_eq!(hsv_to_rgb(120.0, 1.0, 1.0), (0, 255, 0));
    }

    #[test]
    fn hsv_pure_blue() {
        assert_eq!(hsv_to_rgb(240.0, 1.0, 1.0), (0, 0, 255));
    }

    #[test]
    fn hsv_black() {
        assert_eq!(hsv_to_rgb(0.0, 0.0, 0.0), (0, 0, 0));
    }

    #[test]
    fn hsv_white() {
        assert_eq!(hsv_to_rgb(0.0, 0.0, 1.0), (255, 255, 255));
    }

    #[test]
    fn hsv_hue_wraps_negative() {
        // -120° ≡ 240° → blue
        assert_eq!(hsv_to_rgb(-120.0, 1.0, 1.0), (0, 0, 255));
    }

    #[test]
    fn hsv_hue_wraps_over_360() {
        // 480° ≡ 120° → green
        assert_eq!(hsv_to_rgb(480.0, 1.0, 1.0), (0, 255, 0));
    }

    #[test]
    fn raw_is_identity() {
        for (r, g, b) in [(0, 0, 0), (255, 128, 64), (1, 2, 3)] {
            assert_eq!(Style::Raw.apply(r, g, b, 0, 100), (r, g, b));
        }
    }

    #[test]
    fn silence_stays_black_for_all_styles() {
        for style in [Style::Normal, Style::Angry, Style::Frozen, Style::Happy] {
            let out = style.apply(0, 0, 0, 50, 100);
            assert_eq!(out, (0, 0, 0), "style produced non-black for silent pixel");
        }
    }

    #[test]
    fn non_zero_energy_produces_colour() {
        for style in [Style::Normal, Style::Angry, Style::Frozen, Style::Happy] {
            let (r, g, b) = style.apply(200, 200, 200, 50, 100);
            assert!(
                r > 0 || g > 0 || b > 0,
                "style produced black for non-silent pixel"
            );
        }
    }

    #[test]
    fn styles_produce_distinct_output() {
        let styles = [Style::Normal, Style::Angry, Style::Frozen, Style::Happy];
        let pixel = (180u8, 120u8, 60u8);
        let results: Vec<_> = styles
            .iter()
            .map(|s| s.apply(pixel.0, pixel.1, pixel.2, 37, 100))
            .collect();

        let first = results[0];
        assert!(
            results.iter().any(|&r| r != first),
            "all styles produced identical output"
        );
    }

    // At x=0, t=0 -> hue=45° (yellow): R and G should dominate, B is minimum.
    // Note: sat=200/255 < 1.0, so m = v-c > 0 and B = m*255 > 0 (not exactly 0).
    #[test]
    fn angry_first_pixel_is_yellow_ish() {
        let (r, g, b) = Style::Angry.apply(200, 200, 200, 0, 1000);
        assert!(r > 0 && g > 0, "Angry hue=45° should have red and green");
        assert!(b < r && b < g, "Angry hue=45° should have blue as minimum channel, got r={r} g={g} b={b}");
    }

    // Frozen hue range 140°–160° (green-cyan sector, 120–180°): red is the minimum channel.
    // Note: sat=50/255 < 1.0, so m = v-c > 0 and R = m*255 > 0 (not exactly 0).
    #[test]
    fn frozen_has_no_red() {
        for x in [0, 250, 500, 750, 999] {
            let (r, g, _b) = Style::Frozen.apply(200, 200, 200, x, 1000);
            assert!(r < g, "Frozen pixel at x={x} should have r<g (red is minimum), got r={r} g={g}");
        }
    }

    #[test]
    fn frozen_is_less_saturated_than_angry() {
        let pixel = (200u8, 200u8, 200u8);
        let sat = |(r, g, b): (u8, u8, u8)| {
            let mx = r.max(g).max(b) as i32;
            let mn = r.min(g).min(b) as i32;
            mx - mn
        };

        let s_frozen = sat(Style::Frozen.apply(pixel.0, pixel.1, pixel.2, 0, 1000));
        let s_angry  = sat(Style::Angry.apply(pixel.0, pixel.1, pixel.2, 0, 1000));
        assert!(
            s_frozen < s_angry,
            "Frozen saturation ({s_frozen}) should be lower than Angry ({s_angry})"
        );
    }

    #[test]
    fn happy_is_brighter_than_normal() {
        let pixel = (180u8, 180u8, 180u8);
        let brightness = |(r, g, b): (u8, u8, u8)| r as u32 + g as u32 + b as u32;

        // Use x=0 so both styles start at hue=0
        let b_happy  = brightness(Style::Happy.apply(pixel.0, pixel.1, pixel.2, 0, 1000));
        let b_normal = brightness(Style::Normal.apply(pixel.0, pixel.1, pixel.2, 0, 1000));
        assert!(
            b_happy > b_normal,
            "Happy brightness ({b_happy}) should exceed Normal ({b_normal})"
        );
    }

    #[test]
    fn apply_is_deterministic() {
        let pixel = (100u8, 150u8, 200u8);
        for style in [Style::Raw, Style::Normal, Style::Angry, Style::Frozen, Style::Happy] {
            let a = style.apply(pixel.0, pixel.1, pixel.2, 42, 1000);
            let b = style.apply(pixel.0, pixel.1, pixel.2, 42, 1000);
            assert_eq!(a, b);
        }
    }
}
