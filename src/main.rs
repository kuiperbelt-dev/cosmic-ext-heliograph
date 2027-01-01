use cosmic::iced::Size;
use cosmic_ext_heliograph::app::{App, Cli, DEFAULT_SIZE, MIN_SIZE};
use cosmic_ext_heliograph::prefs::Prefs;
use cosmic_ext_heliograph::{daemon, send};

const USAGE: &str = "usage: cosmic-ext-heliograph [gui]\n       cosmic-ext-heliograph daemon [options]\n       cosmic-ext-heliograph send FILE...\n       cosmic-ext-heliograph --version | --help";

/// The window, or the one that is open already, which `flags` go to.
fn window(flags: Cli) {
    let last = Prefs::load();
    let size = if last.width >= MIN_SIZE.0 && last.height >= MIN_SIZE.1 {
        (last.width, last.height)
    } else {
        DEFAULT_SIZE
    };
    let settings = cosmic::app::Settings::default()
        .size(Size::new(size.0, size.1))
        .size_limits(
            cosmic::iced::Limits::NONE
                .min_width(MIN_SIZE.0)
                .min_height(MIN_SIZE.1),
        );
    if let Err(e) = cosmic::app::run_single_instance::<App>(settings, flags) {
        cosmic_ext_log::error!("window-failed", "The window could not open: {e}");
        std::process::exit(1);
    }
}

fn main() {
    // Every word after `send` is a file, whatever it looks like.
    let mut words = std::env::args_os().skip(1);
    if words.next().is_some_and(|w| w == "send") {
        let files: Vec<_> = words.collect();
        if files.is_empty() {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
        cosmic_ext_log::start("cosmic-ext-heliograph", env!("CARGO_PKG_VERSION"));
        if let Some(send) = send::run(files) {
            window(Cli { send });
        }
        return;
    }
    // `args()` panics on text that is not UTF-8.
    let args: Vec<String> = match std::env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect()
    {
        Ok(a) => a,
        Err(_) => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    match args.first().map(String::as_str) {
        Some("--version" | "-V") => println!("cosmic-ext-heliograph {}", env!("CARGO_PKG_VERSION")),
        Some("--help" | "-h") => println!("{USAGE}\n{}", daemon::USAGE),
        Some("daemon") => {
            let opts = match daemon::parse(&args[1..]) {
                Ok(o) => o,
                Err(e) => {
                    eprintln!("{e}\n{}", daemon::USAGE);
                    std::process::exit(2);
                }
            };
            cosmic_ext_log::start_quietly(
                "cosmic-ext-heliograph-daemon",
                env!("CARGO_PKG_VERSION"),
            );
            if let Err(e) = daemon::run(opts) {
                cosmic_ext_log::error!("daemon-failed", "The daemon could not run: {e}");
                std::process::exit(1);
            }
        }
        None | Some("gui") => {
            cosmic_ext_log::start("cosmic-ext-heliograph", env!("CARGO_PKG_VERSION"));
            window(Cli::default());
        }
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    }
}
