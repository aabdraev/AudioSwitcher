use std::process::ExitCode;

use audio_switcher::audio::{Audio, Com, Device, Direction};
use audio_switcher::lang::Lang;

type Error = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[&str]) -> Result<(), Error> {
    let text = Lang::current().text();
    let _com = Com::init()?;
    let audio = Audio::new()?;
    let devices = audio.all_devices()?;

    match args {
        [] | ["list"] => print_devices(&devices)?,
        ["volume", number, percent] => {
            let percent: u8 = percent
                .parse()
                .ok()
                .filter(|p| *p <= 100)
                .ok_or(text.bad_volume)?;
            find(&devices, number)?
                .volume()?
                .set_level(f32::from(percent) / 100.0)?;
        }
        ["mute", number, state @ ("on" | "off")] => {
            find(&devices, number)?
                .volume()?
                .set_muted(*state == "on")?;
        }
        ["default", number] => audio.set_default(find(&devices, number)?)?,
        _ => return Err(text.usage.into()),
    }
    Ok(())
}

fn find<'a>(devices: &'a [Device], number: &str) -> Result<&'a Device, Error> {
    number
        .parse::<usize>()
        .ok()
        .and_then(|n| devices.get(n.checked_sub(1)?))
        .ok_or_else(|| Lang::current().text().bad_device.into())
}

fn print_devices(devices: &[Device]) -> Result<(), Error> {
    let text = Lang::current().text();
    for direction in [Direction::Output, Direction::Input] {
        println!("{}:", text.direction(direction));
        for (i, device) in devices
            .iter()
            .enumerate()
            .filter(|(_, d)| d.direction == direction)
        {
            let volume = device.volume()?;
            println!(
                "{} {}. {}: {:.0}%{}",
                if device.is_default { "*" } else { " " },
                i + 1,
                device.name,
                volume.level()? * 100.0,
                if volume.muted()? {
                    format!(" ({})", text.muted)
                } else {
                    String::new()
                },
            );
        }
    }
    Ok(())
}
