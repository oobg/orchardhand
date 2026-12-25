//! Shows the owner's page with a pretend iPhone and a pretend agent. It listens
//! on this computer only and needs neither Tailscale nor an iPhone.
//!
//!     cargo run --example view

use std::{sync::Arc, time::Duration};

use orchardhand::{
    control::{Limits, Press, keys::Layout},
    fake::{Fake, Trouble},
    phone::Point,
    serve::{
        access::Caller,
        desk::{Answer, Desk, Move, Order, Then},
        handover,
        state::{Rights, Store},
        view,
    },
};
use tokio::time::sleep;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Windows gives the main thread 1 MiB of stack, which is too little here.
    let run = || tokio::runtime::Runtime::new().unwrap().block_on(show());
    std::thread::Builder::new()
        .stack_size(orchardhand::STACK_SIZE)
        .spawn(move || run().map_err(|e| e.to_string()))?
        .join()
        .unwrap()?;
    Ok(())
}

async fn show() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::temp_dir().join(format!("ohand-view-{}", std::process::id()));
    let store = Store::open(&dir)?;
    let _serving = handover::serve(&store)?;
    let phone = Fake::with(Trouble::Slow);
    let desk = {
        let phone = phone.clone();
        Desk::open(|| phone, Arc::new(store.clone()), Limits::default(), None)?
    };
    let _view = view::open(store.clone(), desk.clone(), Some(Arc::new(phone))).await?;
    println!("{}", view::address(&store)?);

    let resource = "http://127.0.0.1/mcp".to_owned();
    let (connection, _) = store.update(|s| {
        let app = ("Claude".to_owned(), "example".to_owned());
        s.connect(store.now(), app.0, app.1, Rights::ALL, resource)
    })?;
    let caller = Caller {
        connection,
        app: "Claude".into(),
    };
    tokio::select! {
        () = work(desk, caller) => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// Taps, types, sends batches and opens an app, with a few requests waiting most of the time.
async fn work(desk: Desk, caller: Caller) {
    for round in 0..=usize::MAX {
        let Answer::View(seen) = desk.submit(caller.clone(), Order::Screenshot).await else {
            sleep(Duration::from_millis(500)).await;
            continue;
        };
        let capture = seen.capture;
        let tap = |x, y| Order::Tap {
            at: Point::new(x, y).expect("it is on the screen"),
            press: Press::Long(Duration::from_millis(900)),
            capture,
            then: Then::Nothing,
        };
        let text = Order::Type {
            text: "apples".into(),
            keyboard: Layout::English,
            keep_words: false,
            capture,
            then: Then::Picture,
        };
        let step = |x| Move::Tap {
            at: Point::new(x, 0.33).expect("it is on the screen"),
            press: Press::Once,
        };
        let batch = Order::Batch {
            steps: vec![step(0.3), step(0.6), Move::Home],
            capture: Some(capture),
            then: Then::Nothing,
        };
        // A capture is good for one input, and opening an app needs none.
        let input = match round % 3 {
            0 => tap(0.5, 0.89),
            1 => text,
            _ => batch,
        };
        let open = Order::Open {
            app: "com.example.orchard".into(),
            link: None,
            then: Then::Picture,
        };
        let orders = [input, open.clone(), open];
        let mut all = Vec::new();
        for order in orders {
            let (desk, caller) = (desk.clone(), caller.clone());
            all.push(tokio::spawn(
                async move { desk.submit(caller, order).await },
            ));
            // So that they arrive in this order.
            sleep(Duration::from_millis(20)).await;
        }
        for one in all {
            let _ = one.await;
        }
        sleep(Duration::from_millis(700)).await;
    }
}
