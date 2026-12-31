const USAGE: &str = "usage: cosmic-ext-heliograph-applet [--version | --help]";

fn main() -> cosmic::iced::Result {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|a| a.to_str()) {
        _ if args.is_empty() => {
            cosmic_ext_log::start("cosmic-ext-heliograph-applet", env!("CARGO_PKG_VERSION"));
            cosmic_ext_heliograph::applet::run()
        }
        Some("--version" | "-V") if args.len() == 1 => {
            println!("cosmic-ext-heliograph-applet {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("--help" | "-h") if args.len() == 1 => {
            println!("{USAGE}");
            Ok(())
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}
