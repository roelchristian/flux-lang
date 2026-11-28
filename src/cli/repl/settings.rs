use flux_lang::PresentationOptions;
use std::io::{self, Write};

#[derive(Clone, Copy, Default)]
enum DisplayMode {
    #[default]
    Auto,
    Plain,
    Structured,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Settings {
    pub(super) presentation: PresentationOptions,
    display: DisplayMode,
}

impl Settings {
    pub(super) fn structured(self, interactive: bool, explicit: bool) -> bool {
        match self.display {
            DisplayMode::Auto => interactive || explicit,
            DisplayMode::Plain => false,
            DisplayMode::Structured => true,
        }
    }

    pub(super) fn apply(&mut self, args: &str, out: &mut dyn Write) -> Result<(), String> {
        let mut words = args.split_whitespace();
        let Some(key) = words.next() else {
            return self.describe(out).map_err(|error| error.to_string());
        };
        let value = words.next().ok_or(SET_USAGE)?;
        if words.next().is_some() {
            return Err(SET_USAGE.into());
        }
        match key {
            "rows" => self.presentation.max_rows = count(value, "rows", 1024)?,
            "cols" => self.presentation.max_columns = count(value, "cols", 128)?,
            "ascii" => {
                self.presentation.ascii = match value {
                    "on" | "true" | "1" => true,
                    "off" | "false" | "0" => false,
                    _ => return Err(":set ascii expects on or off".into()),
                };
            }
            "precision" => {
                self.presentation.precision = match value {
                    "auto" | "default" => None,
                    x => Some(count(x, "precision", 17)?),
                };
            }
            "display" => {
                self.display = match value {
                    "auto" => DisplayMode::Auto,
                    "plain" => DisplayMode::Plain,
                    "structured" => DisplayMode::Structured,
                    _ => return Err(":set display expects auto, plain, or structured".into()),
                };
            }
            _ => return Err(format!("unknown REPL setting `{key}`")),
        }
        Ok(())
    }

    fn describe(&self, out: &mut dyn Write) -> io::Result<()> {
        let p = self.presentation;
        let ascii = if p.ascii { "on" } else { "off" };
        let precision = p.precision.map_or_else(|| "auto".into(), |n| n.to_string());
        let display = match self.display {
            DisplayMode::Auto => "auto",
            DisplayMode::Plain => "plain",
            DisplayMode::Structured => "structured",
        };
        writeln!(
            out,
            "rows {}\ncols {}\nascii {ascii}\nprecision {precision}\ndisplay {display}",
            p.max_rows, p.max_columns,
        )
    }
}

const SET_USAGE: &str = "usage: :set [rows|cols|ascii|precision|display VALUE]";

fn count(s: &str, key: &str, max: usize) -> Result<usize, String> {
    s.parse::<usize>()
        .ok()
        .filter(|value| (1..=max).contains(value))
        .ok_or_else(|| format!(":set {key} expects a positive integer up to {max}"))
}
