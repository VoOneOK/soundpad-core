use std::io::{self, Write};

#[derive(Debug)]
pub struct UIDevice {
    pub name: String,
    pub rate: u32,
    pub channels: u16,
}

#[derive(Debug)]
pub struct UIContext {
    pub input: UIDevice,
    pub output: UIDevice,
    pub cable: UIDevice,
    pub io_ratio: f64,
    pub ic_ratio: f64,
}

use crate::volume;

pub fn run_ui(context: &UIContext, last_output: &str) -> Result<String, String> {
    println!("{}[2J", 27 as char);

    println!("Commands                                         | State");
    println!(
        "  exit/q - exits soundpad                        |   Input: {} ({} * {})",
        context.input.name, context.input.channels, context.input.rate,
    );
    println!(
        "  restart - restarts app                         |   Output: {} ({} * {})",
        context.output.name, context.output.channels, context.output.rate,
    );
    println!(
        "  upload x path_to_file - upload sound to slot x |   Cable: {} ({} * {})",
        context.cable.name, context.cable.channels, context.cable.rate,
    );
    println!(
        "  play x - play sound x                          |   I -> O Ratio: {:.6}",
        context.io_ratio
    );
    println!(
        "  stop - stop currently playing sound            |   I -> C Ratio: {:.6}",
        context.ic_ratio
    );
    println!("  list - list sounds                             |   ");
    println!("  edit x name volume - edit sound                |   ");
    println!("  delete x - delete sound                        |   ");
    println!(
        "  micvol x - microphone volume (0 - {})         |   ",
        volume::MAX_PERCENT
    );
    println!(
        "  soundsvol x - sounds volume (0 - {})          |   ",
        volume::MAX_PERCENT
    );

    println!("{}", last_output);
    print!("> ");
    io::stdout().flush().unwrap();

    let mut command = String::new();

    match io::stdin().read_line(&mut command) {
        Ok(_) => {
            return Ok(command);
        }
        Err(e) => {
            return Err(format!("Input error: {}. Try again", e));
        }
    }
}
