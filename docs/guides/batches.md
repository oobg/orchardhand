# Send several steps at once

A batch sends up to 20 steps in one request, in up to 120 seconds unless you set another `time`. Use it for Calculator and
other screens you know, where looking after every tap takes too long. It is part of the [Rust module](open-connection.md),
not of the commands.

On a real iPhone, six taps with a capture at the end took 5.5 seconds, against 10.9 seconds one by one. In a later
version, the same batch took 3.8 seconds without the capture and 6.3 seconds with it. Each was measured once.

## Example

This taps two points in Calculator. The points are examples, so take yours from the picture.

```rust
use orchardhand::{
    control::{Batch, Control, Expect, Limits, Press, Step, Target, iphone::Tailscale},
    phone::Point,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let host = std::env::var("OHAND_HOST")?.parse()?;
    let pairing = std::env::var("OHAND_PAIRING_FILE")?.into();
    let control = Control::start(Tailscale::new(host, pairing), Limits::default());

    let shot = control.capture().await?;
    std::fs::write("now.png", &shot.png)?;
    // Look at now.png here. Naming the capture below says that you did.

    let tap = |x, y| {
        Point::new(x, y).map(|point| Step::Tap {
            target: Target::Point(point),
            press: Press::Once,
        })
    };
    let batch = Batch {
        expect: Some(Expect::App("com.apple.calculator".into())),
        seen: Some(shot.id),
        steps: vec![tap(0.15, 0.7)?, tap(0.85, 0.7)?],
        ..Batch::default()
    };
    let report = control.batch(batch).await;
    println!("{} steps done", report.done.len());
    if let Some(stopped) = report.stopped {
        println!(
            "stopped at step {}: {:?}",
            stopped.step, stopped.report.outcome
        );
    }
    control.close().await;
    Ok(())
}
```

`expect` names the app, and `seen` says that you looked at this capture. To try taps without writing a program, use
`taps` in the [example](open-connection.md#try-it).

## Steps

| Step | What it does |
| --- | --- |
| `Tap` | Taps a point, or an element once it is there and holds still |
| `TapRead` | Reads the text of the screen and taps what your `Picker` chooses there, once it is there and holds still |
| `Type` | Types into the focused field. With `Field::Focused`, right after the tap on it |
| `Scroll` | Scrolls one step, or until an element is visible |
| `Open` | Opens an app. The batch expects that app from then on |
| `Go` | Goes home, back or to the [app switcher](open-connection.md#move-between-apps). After the app switcher, open an app or go somewhere before the next input |
| `Wait` | Goes on as soon as a condition holds, and stops if it does not in time |
| `Check` | Stops unless a condition holds now |
| `Pause` | Waits a fixed time |
| `Capture` | Takes a picture for you to look at later. It does not allow further steps |

**A `Selector` finds nothing on a real iPhone yet.** There, a step or condition that needs one stops the batch.
That leaves taps on points, `TapRead`, moving between apps, pauses, and typing with `Field::Focused`. That one reads the text of the
screen. The tap before it has to be on a field, and only that field gets the text. When another one of the same type has
the same name and left edge, nothing is tapped. A field with a unique name can move and change width as the keyboard
appears. The batch waits for the cursor but stops as soon as two fields match the tap. Before the first key, it checks
the field and its text again. It cannot tell when one field replaces another and they look identical in every reading.

Once the batch identifies the tapped field and confirms it has the cursor, the batch stops if the field appears
protected. A literal asterisk (`*`) can also stop the batch because it looks like a masked character.

After typing, the batch stops if it cannot tell which field holds the text. Check the field before typing again.
If the field becomes unclear before a later key, the batch keeps the confirmed typing step in `done` and skips the key.

With `into`, the text goes into the field that your `Picker` chooses, and the tap before may be on a button that opens it. The
batch goes on only when the field shows the text. It was only tried with a pretend iPhone.

A tap at a point can lead to a text only as the first step. After any other step, also after `Open` or `Go`, the batch is
refused. So look for the field by its name, or end the batch there, look at the screen and send the rest.

## When it stops

The first failed step ends the batch, and so does another app, the lock screen or an unknown result. Nothing is repeated.

- `done` lists the finished steps. `stopped` says which step ended it and why.
- Quick taps can reach another app while its switch notification is in transit. A change on an untouched
  key can stop the row early. After the last lift the phone is asked directly which app is in front.
  If the app changed or the final check failed,
  `stopped.step` identifies the first unconfirmed tap (`Outcome::Unknown`) and `more_sent` counts the later
  taps that may also have arrived. Inspect the screen before continuing.
- `change` tells whether the screen changed. Set `show` to also get the screen at the end. When there is none, `not_shown` says why.
- `Halt::stop` ends the batch between steps. `Control::stop` also cuts a press short.

## Keep it safe

- Put sending, paying and deleting in a request of its own, after a new look at the screen. A batch cannot take back what
  it already did.
- List apps to leave alone in `keep_out`. The batch never opens them. It stops when one is in
  front, unless the next step leaves it.
- Set a `Gate` to be asked before every step, for example to wait for the owner's approval.
