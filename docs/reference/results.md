# Results and reasons

These are the results of the [Rust module](../guides/open-connection.md). The commands of `ohand` have
[results](../cli.md#results), reasons and [exit codes](commands.md#exit-codes) of their own. `ohand help results` lists
them all.

## Outcomes

| `Outcome` | Meaning | What to do |
| --- | --- | --- |
| `Sent` | Everything went out. The app may still have ignored it | Look at the screen |
| `NotSent` | Nothing reached the iPhone | Fix the reason and try again |
| `Unknown` | Some of it may have reached the iPhone | **Do not repeat it.** Look at the screen first |

After `Unknown`, touches, keys and text are refused with `LookFirst` until you capture or read the screen. Opening an
app, going home or back, the app switcher and Lock still work, because doing them twice does no harm. Quitting and
reopening an app has to wait.

A pending or unclear foreground change can stop a touch with `Interrupted` before it goes out.
The foreground is checked again after permission returns. A different app or a lock stops the touch.
After the listener ends, a fresh check must confirm the target app before a touch can proceed.
A reply from a previous listener cannot authorize a tap on its replacement, even if the screen stayed still.
If permission returns after the deadline, the next touch is refused with `OutOfTime`.

## What a report contains

| Field | Meaning |
| --- | --- |
| `outcome`, `reason` | How the input ended, and what went wrong or still has to be checked |
| `front`, `front_changed` | The app in front afterwards, and whether it changed |
| `change` | `Changed`, `Same` or `NotCompared` |
| `screen`, `capture` | The screen afterwards. A capture only stands in when the screen could not be read |
| `basis`, `checked` | What the check before and after rests on: elements, a capture or the screen stream |
| `settled` | Whether the screen stopped changing in time |
| `input` | Number of the input in the [events](events.md) |
| `scrolled`, `typed`, `opened`, `restarted` | Details of that kind of input |

## Reasons

### Connection and waiting

| `Reason` | Meaning |
| --- | --- |
| `NotConnected` | There is no connection to the iPhone |
| `Busy` | Too many requests are waiting. The limit is 16 |
| `Waited` | Other requests took too long. The limit is 30 seconds |
| `TooSlow` | The iPhone answers too slowly to send an input safely |
| `OutOfTime` | The request took too long |
| `NoScreen` | The screen could not be read |
| `Phone` | A call to the iPhone failed |

### Stopped from outside

| `Reason` | Meaning |
| --- | --- |
| `CallerLeft` | Whoever asked is gone |
| `Interrupted`, `StoppedBecause` | `Control::stop` or `stop_because` ended it |
| `Halted` | `Halt` ended the batch |
| `Stopped` | The connection was closed for good |

### The app in front

| `Reason` | Meaning |
| --- | --- |
| `NoExpectedApp` | Name the app the input is for |
| `WrongApp` | Another app is in front, or the iPhone is locked |
| `NotInFront` | The app was opened but is not in front |
| `OtherApp` | The tap went out, and another app is in front now. `Report::front` says which |
| `NotMoved` | The button went out, but the iPhone is still somewhere else |
| `NoEarlierApp` | No earlier app was seen, so there is none to go back to. Open one by name |
| `AppNotChecked` | Sent, but nobody could check the app in front |
| `AppHidden` | This iPhone does not say which app is in front. Check that Developer Mode is on |
| `KeptOut` | The app is on the list to leave alone |
| `Refused` | The `Gate` refused the step |

`Reason::front` returns the app that was in front. The message leaves it out, because it may name a private app.

### The screen

| `Reason` | Meaning |
| --- | --- |
| `LookFirst` | An earlier input is unknown. Capture or read the screen first |
| `TopEdge` | With apps to keep out of: a finger would begin at the top edge, where iOS opens something over the app. Begin at 0.08 of the height or lower |
| `BottomEdge` | The same at the bottom edge, where iOS leaves the app or opens something over it. Begin at 0.95 of the height or higher up |
| `MayBeCovered` | The screen does not say whether Control Center covers the app. Capture it, look, and name that capture |
| `CoveredBySystem` | Control Center or something else of the system covers the app |
| `Landscape` | The direction changed or did not match the screen size (`screen_turned`). Read the screen again |
| `OrientationUnknown` | The direction is unknown or upside down. Wait for a supported direction and read again |
| `Incomplete` | The iPhone did not send everything that is on its screen, so nothing of it is tapped |
| `NotPicked` | No element of the screen that was read could be chosen. The text says why |

### Finding an element

| `Reason` | Meaning |
| --- | --- |
| `BlankSelector` | Give at least one condition |
| `NotFound` | Nothing matches. It lists what is on screen |
| `Ambiguous` | Several match. It lists them |
| `OldMark` | The mark is from an earlier reading |
| `OtherFieldText` | Only for a text by a reading: the text in a field changed since then. It does not say which field. Nothing was typed |
| `Moved`, `Covered`, `Disabled`, `OffScreen` | The element cannot be tapped now |
| `Overlapped` | Another element is in the same place, and the iPhone does not say which is on top. It gives the type and the frame of that element, without its text, and whether the iPhone gave a point of its own for the tap, only the middle, or none |
| `StillThere` | The element did not go away |

### Touch and text

| `Reason` | Meaning |
| --- | --- |
| `StillDown` | A finger or key may still be down, because the iPhone did not confirm the release |
| `SecondTapUnsafe` | Nobody could tell in time that a second tap would go to the same screen |
| `NoField` | No text field has the keyboard |
| `SecureField` | The field hides its text, or it is for a password or a code. Its owner has to fill it in |
| `FieldUnclear` | With `Field::Focused`: the name of the field does not say what it is for, no field was at the point of the tap before it, or another field has the keyboard. Nothing was typed |
| `SameFields` | In a batch: another field has the same type, name and left edge, so nothing was tapped. Tap one on its own, look, and then type |
| `KeyboardUnknown` | The text depends on the keyboard, which is not known |
| `CannotType` | The keys cannot produce the whole text, or a line break needs explicit permission to press Return. Nothing was typed. See [line breaks and symbols](../cli.md#line-breaks-and-symbols) |
| `NotCleared` | The field could not be emptied |
| `ReturnHeldBack` | The text went out, but not Return, because the field did not confirm the text |
| `NotConfirmed` | The keys went out, but nobody checked the field |
| `SpacesMissing` | Spaces were lost. Compare the field with the text |
| `OtherText` | The field holds something else than the text |
| `Restyled` | The iPhone or the app changed quotes, dots or dashes of the text, or how a sentence starts |
| `WordsChanged` | The iPhone or the app wrote these words in another way, as auto-correction does. The first word is 1. A batch stops there |
| `FieldChanged` | The keyboard went to another field, so typing stopped |
| `CapsHeld` | Caps Lock went up late, so the capitals may be locked. Typing stopped |

### Other

| `Reason` | Meaning |
| --- | --- |
| `Invalid` | The request itself is wrong. The message says how |
| `AppChoice` | Not exactly one installed app has that name |
| `AppsSilent` | Opening an app got no answer in time, but the iPhone still said what is in front. Look at the screen first. A restart of the iPhone helped the one time that this was seen |
| `AppsUnlisted` | The list of apps got no answer in time, or it is too soon to ask again. Open the app by its bundle ID, which can work all the same |
