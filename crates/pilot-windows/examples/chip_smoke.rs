//! Manual smoke test for the on-screen chip overlay.
//!
//! Not run by `cargo test` because it opens a visible window:
//!   cargo run -p pilot-windows --example chip_smoke
//!   cargo run -p pilot-windows --example chip_smoke -- blocking "Ahoj"

use std::thread;
use std::time::Duration;

use pilot_windows::{show_chip_blocking, Chip};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("blocking") {
        let text = args
            .get(1)
            .cloned()
            .unwrap_or_else(|| "Blokující chip: Hotovo!".to_string());
        if let Err(err) = show_chip_blocking(&text, 3.0) {
            eprintln!("chip error: {err}");
            std::process::exit(1);
        }
        println!("blocking ok");
        return;
    }

    if args.first().map(String::as_str) == Some("timer") {
        // Shows "Ahoj" and waits without calling hide(): the auto-hide timer
        // (4.0 s + 0.06 s * 4 chars = 4.24 s) must hide it.
        match Chip::spawn() {
            Ok(chip) => {
                chip.show_text("Ahoj");
                thread::sleep(Duration::from_millis(5200));
                chip.close();
                println!("timer ok");
            }
            Err(err) => {
                eprintln!("chip error: {err}");
                std::process::exit(1);
            }
        }
        return;
    }

    match Chip::spawn() {
        Ok(chip) => {
            chip.show_text("Ahoj! Toto je Pilot — velký textový chip.");
            thread::sleep(Duration::from_millis(3000));
            chip.show_text("Druhá zpráva: Příliš žluťoučký kůň úpěl ďábelské ódy. A ještě delší text, aby se zalomil na více řádků, protože chip má maximální šířku 65 % obrazovky.");
            thread::sleep(Duration::from_millis(3500));
            chip.hide();
            thread::sleep(Duration::from_millis(300));
            chip.show_text("Znovu zobrazeno po hide.");
            thread::sleep(Duration::from_millis(3000));
            chip.close();
            println!("chip ok");
        }
        Err(err) => {
            eprintln!("chip error: {err}");
            std::process::exit(1);
        }
    }
}
