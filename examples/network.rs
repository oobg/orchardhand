//! Read what a Safari tab on a real iPhone sends and receives.
//!
//! ```sh
//! export OHAND_HOST=<Tailscale address> OHAND_PAIRING_FILE=<file>
//! cargo run --example network
//! cargo run --example network -- 3 --seconds 30 --cookies --body /api/cart
//! ```
//!
//! Without a number it lists the tabs, and with one it listens to that tab. Load
//! the page on the iPhone while it listens. It never loads or changes a page, and
//! never turns on Web Inspector. Ctrl-C ends it early and still prints the report.

use std::{error::Error, net::IpAddr, path::PathBuf, time::Duration};

use clap::Parser;
use orchardhand::{
    cli::{rules::Rules, saved},
    native::{Native, REMOTE_PAIRING_PORT},
    network::{Asked, Inspector},
};

#[derive(Parser)]
struct Args {
    /// The number of a tab, from the list
    tab: Option<u64>,
    #[arg(long, default_value_t = 20)]
    seconds: u64,
    /// Show the names in the bodies of requests whose address contains this
    #[arg(long)]
    body: Vec<String>,
    /// List the cookies of the page, without their values
    #[arg(long)]
    cookies: bool,
    #[arg(long)]
    json: bool,
    #[arg(long, env = "OHAND_HOST", hide_env_values = true)]
    host: IpAddr,
    #[arg(long, env = "OHAND_PAIRING_FILE", hide_env_values = true)]
    pairing_file: PathBuf,
}

#[tokio::main]
async fn main() {
    if let Err(e) = run(Args::parse()).await {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

async fn run(args: Args) -> Result<(), Box<dyn Error>> {
    let rules = Rules::in_folder(saved::folder()?);
    let protected = rules.permit().map_err(|why| why.message)?.protected();
    let port = REMOTE_PAIRING_PORT;
    let mut iphone = Native::over_network(args.host, port, &args.pairing_file, None).await?;
    let mut inspector = Inspector::open(&mut iphone, protected).await?;
    let result = show(&mut inspector, args).await;
    // They help to find out why something did not work.
    let names = inspector.unfamiliar();
    if result.is_err() && !names.is_empty() {
        eprintln!("Names that are not known: {}.", names.join(", "));
    }
    result
}

async fn show(inspector: &mut Inspector, args: Args) -> Result<(), Box<dyn Error>> {
    let Some(tab) = args.tab else {
        let tabs = inspector.tabs().await?;
        if args.json {
            println!("{}", serde_json::to_string(&tabs)?);
            return Ok(());
        }
        println!("{} tabs.", tabs.len());
        for tab in tabs {
            let taken = if tab.taken {
                ", in use by another inspector"
            } else {
                ""
            };
            println!("{}. {}, {}{taken}", tab.number, tab.title, tab.address);
        }
        return Ok(());
    };
    let asked = Asked {
        time: Duration::from_secs(args.seconds),
        bodies: args.body,
        cookies: args.cookies,
    };
    eprintln!("Listening for up to {} seconds.", args.seconds);
    let stop = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let report = inspector.watch(tab, &asked, stop).await?;
    if args.json {
        println!("{}", report.json());
    } else {
        print!("{}", report.plain());
    }
    Ok(())
}
