# Screen tree format

**The result of reading an iPhone's screen is passed around in one form only: the JSON in this document.** The format is named `ohand.tree` and its version is `1`. `ohand screen --json` prints this JSON, and `ohand screen` prints the short text in section 6.

An implementation has to keep to four things.

1. **Leave unknown values `null`.** Do not fill in false, 0 or an empty string.
2. **Use an element number only together with its screen number.** Reading the screen again also gives new element numbers (section 3).
3. **Leave out the value of an element that may be a password field** (section 4).
4. **Never pass on incomplete data as if it were complete** (section 5).

The values come from [`remoteAXService`](screen-reading-protocol.md). To check by machine, use the [JSON Schema](screen-tree.schema.json). The [accessibility check](../check.md) reads this format.

## 1. Overall shape

Every key is always there. If a value is not known, the key is not left out but set to `null`.

| Key | Type | Meaning |
| --- | --- | --- |
| `format` | `"ohand.tree"` | Name of the format |
| `version` | integer | Version of the format. Now `1` |
| `screen_id` | string | Screen number (section 3) |
| `captured_at` | string | When the screen data used here arrived. UTC, RFC 3339. A repeated quick read can keep this time and issue a new `screen_id` while the same listener and screen remain current. Elapsed time alone does not force a scan. |
| `took_ms` | integer | Milliseconds from asking for the screen until this data arrived. Reusing a monitored screen keeps its original duration. May be missing in trees made before it was added. |
| `complete` | true/false | Whether everything that was asked for arrived (section 5) |
| `missing` | list of strings | What was asked for and did not arrive. Empty when complete |
| `not_requested` | list of strings | What a quick reading leaves out: `identifier`. Empty for any other reading. May be missing in trees made before it was added. |
| `warnings` | list of strings | Problems the user has to know about (section 5) |
| `app.name` | string or `null` | Name of the app, in the language of the device. |
| `app.bundle_id` | string or `null` | We have not confirmed a way to get it from this service. Set only when it was confirmed through another service. |
| `screen.width`, `screen.height` | number or `null` | Screen size in points |
| `screen.orientation` | `"portrait"`, `"landscape_left"`, `"landscape_right"`, `"upside_down"`, `null` | Orientation. Never guessed from the size. Set only when confirmed as described in section 3. |
| `elements` | list | The elements, in the order the device sent them. The app itself is left out. At most 3000. If there were more, `elements` is in `missing`. |

A reader ignores keys it does not know. Adding keys or new kinds of `type` keeps the version. Removing a key or changing its meaning raises it. An unknown version is not read but treated as an error.

## 2. Elements

| Key | Type | Meaning and evidence |
| --- | --- | --- |
| `ref` | string | Short number: `e1`, `e2`, … in order |
| `type` | string | One of the list below |
| `name` | string or `null` | Attribute 3. `""` when an empty string came, `null` when the attribute is missing |
| `value` | string or `null` | Attribute 53. Read it together with `value_status`. |
| `value_status` | string | How to take `value` (section 4) |
| `on` | true/false or `null` | On or off. False when a switch has the value `0`, true when it has `1`. Otherwise `null` |
| `enabled` | true/false or `null` | False when trait bit 8 is set. True for a `button` without it. Otherwise `null` |
| `focused` | true/false or `null` | For `text_field`, `password_field` and `search_field`: whether typed text goes there (trait bit 21). `null` for every other kind. May be missing in trees made before it was added. |
| `frame` | object or `null` | Attribute 21. `x`, `y`, `width`, `height` |
| `tap` | object or `null` | Where to press. `x`, `y` and its basis `source` |
| `parent` | string or `null` | The `ref` of the parent. Only confirmed relations. |
| `identifier` | string or `null` | Attribute 25. A name set by the app. Many apps set none. |
| `withheld` | list of strings | Which of `name` and `identifier` were left out because they contain a hidden value (section 4). They are `null` then. May be missing in trees made before it was added. |
| `raw.bits` | list of integers | Positions of the bits that are set in attribute 77, smallest first |

- **`on` and `enabled` were compared with the picture on an iPhone 13 Pro Max with iOS 27.2.1**: one switch that was on and one that was off in Settings, a checked checkbox on a web page, and a disabled and an enabled button in Safari and on a web page.
- **`parent` is always `null` for now.** The attributes for child elements are reported to have gaps. The reading order is the order of `elements`.
- **Traits are not given as one number.** Integers above 2 to the power of 53 change in some languages that read JSON. So they are given as bit positions.
- If an element cannot be decoded, only that element is left out and `elements` is put in `missing`.

### Kinds

Check from the top and use the first that matches.

| `type` | Condition | How certain |
| --- | --- | --- |
| `password_field` | bit 24 | Seen on a web page on a real iPhone. Not yet seen in an app. |
| `switch` | bit 53 | Seen on a real iPhone, also for a checkbox on a web page |
| `search_field` | bit 10 | Seen on a real iPhone |
| `text_field` | bit 18 | Seen on a real iPhone. The address field of Safari and web pages. |
| `link` | bit 1 | Reported |
| `key` | bit 5 | Seen on a real iPhone. The digits of Calculator are included too. |
| `button` | bit 0 | Seen on a real iPhone |
| `heading` | bit 16 | Seen on a real iPhone |
| `text` | bit 6 | Seen on a real iPhone |
| `unknown` | everything else | |

`image`, `slider` and `tab` are only reserved names. **They are not used and stay `unknown` until we have confirmed how to tell them apart.** A reader treats a kind that is not in the list like `unknown`. On [one Safari page](../observations.md#pictures-in-safari), four pictures had type `unknown` with bit 2 set. The accessibility check uses this bit without changing the tree.

### Where to press

1. If attribute 1 came and lies inside `frame`, use that point and set `source` to `"device"`.
2. If not, use the middle of the part of `frame` that is visible on screen and set `source` to `"center"`.
3. If no point can be found, the point is off screen or the visible area is 0, `tap` is `null`.
4. Keep `tap` in the coordinates of the displayed interface. The control module checks the direction and dimensions before using it.

The origin is the top left of the screen. A control module that needs coordinates from 0 to 1 divides `x` by `screen.width` and `y` by `screen.height`.

Taps on positions that were read hit the right keys in Calculator and the right controls in Safari. For the focused address field of Safari, attribute 1 was `{0, 0}`, far outside of the field, which is why it has to lie inside `frame`. Elements inside a Home Screen widget are reported to come with positions relative to the widget.

**The middle says nothing about what is on top.** The header of UIKit says that the point is the middle of the frame unless the app sets another. So when something else is there too, the answer says whether attribute 1 was a point of its own (more than 1 point away from the middle), only the middle, or missing, and nothing is pressed in all three cases. What it is for the buttons in the list of tabs in Safari was not recorded yet.

## 3. Screen numbers and element numbers

`screen_id` is made anew for every reading. It is a new number even if the screen is the same. It joins random characters chosen when the reading process starts and a counter, like `7f3a-12`, so it does not repeat when the process starts again. Do not interpret it, only compare whether it is the same.

An element number is taken together with its `screen_id`. When only the number is given, as in `ohand tap --on e5` in a terminal, it refers to the screen printed last. If it is not the screen printed last or the connection has changed, nothing is sent. The reason is `stale_screen`.

### Pressing one at a time

**If all of these hold, press at once without reading again.**

- The screen data arrived less than 3 seconds ago, measured as elapsed time that does not change when the clock is set.
- No input was sent since. An input with an unknown result counts as sent.
- The app in front is the same and the iPhone is not locked.

If any does not hold, read the screen again and look for an element with the same `type`, `name`, `identifier` and `frame`. If `identifier` is in `missing` or `not_requested` of either reading, leave it out of the comparison. **Only if there is exactly one**, press the newly read `tap`. If there is none or more than one, nothing is sent. The reason is `element_changed`.

The 3 seconds are a starting value, to be set by measuring on a real iPhone. The app may change the screen by itself even within 3 seconds, and then something else may be pressed.

Pressing by name uses a screen read under the same conditions. It presses only if exactly one element has the identical `name`. If there is none, the reason is `not_found`. If there are two or more, the reason is `ambiguous` and the `ref` of the candidates is returned.

### When the screen changes before the press

Getting ready takes about a second, and a dialog may open meanwhile. `Control::tap_read` reads the screen and presses in one turn, and keeps to these rules instead of the 3 seconds.

1. If the screen stream was already open and the screen stayed still from the start of the reading until the press, press.
2. If not, read again. Everything about the screen is checked again, and the caller chooses again. It has to be the same element: the same `type`, `name`, `identifier`, `frame`, `tap`, `on` and `enabled`.
3. **Everything else has to say the same too**, because an `OK` may belong to another dialog by then: the same elements in the same order, with the same `type`, `name` and `value`. Only a time or a percentage may differ, when it is the whole text, like `9:59`, `오후 3:05` or `87%`. Any other number may be an amount to pay. What is in a field always counts, also a time or a percentage. A value that is `withheld` is compared too, but stays hidden: only a hash is kept, with a key that is new each time the program starts.
4. If the screen changed since the start of that reading too, read once more, three times in all. A change after the last reading means that nothing is sent. One during it is taken for something that keeps moving, like a cursor that blinks.

If rule 2 or 3 fails, the reason is `Moved`, and the new screen comes with the answer. A caller who chose from an earlier reading can give its `screen_id`. Then what callers get of both is compared, also whether something is `withheld`, but not a value that is. The same app has to be in front too, or the reason is `WrongApp`. The last 8 of each reader are kept, and at most 64 in all, so there are fewer when many read. Those of agents that were disconnected go first. Nobody can name the screen of someone else. After an input with an unknown result, or when a finger that stayed down is lifted late, all of them count as changed.

What this does not notice:

- **A change between the last reading and the press**, when the screen keeps moving or there is no stream. That can be about 1.2 seconds.
- A change that the stream missed. It says that something changed, not what.

How often an iPhone needs the second or third reading was not measured.

### Pressing in a batch

**A batch reads the screen once and presses several times.** For example: check, three taps, check.

1. At the start, read the screen once and determine all coordinates of the elements to press before the next check. Given numbers are looked up on the new screen as above. If any cannot be determined, nothing is sent.
2. After the coordinates are set, the screen is not read again. **Input that we sent within the batch does not make numbers invalid.**
3. After a step that will change the screen, whoever makes the batch adds a check. The check reads the screen anew and determines the coordinates of the elements to press after it on the new screen. If that is not possible, it stops there. Elements that first appear on a new screen have no number yet, so they are given by name.
4. Before every tap, check the app in front and the lock. Stop if the app changes or the iPhone locks. Also stop at an input with an unknown result.
5. When the batch ends, all earlier numbers are invalid. The numbers of the screen read in the last check can be used.

Leaving out a check may press the same place on a changed screen. Only press on without a check on screens whose layout stays the same, like the digits of Calculator.

### When not to press

This applies to pressing one at a time and to batches.

- `tap` is `null` or `enabled` is false. The reason is `not_tappable`.
- The direction is unknown or upside down (`orientation_unknown`), changed, or disagrees with the dimensions (`screen_turned`).
- `complete` is false. The reason is `incomplete`.
- `warnings` has `cleanup_unconfirmed`, or it is not known which app was read.
- The place to press lies in the `frame` of another element. The list does not say which of them is on top. The reason is `overlapped`. Only that place counts: when the frames overlap elsewhere, it is pressed. No other place is tried instead. A plain text that lies completely in a field for a few lines (at most 120 points high) does not count.

All the reasons above are `not_sent`. If the result after pressing is not known, it is `unknown`, and it is not pressed again. The app in front and the lock are checked separately, right before the press.

### Whether something covers the app

On an iPhone 13 Pro Max with iOS 27.2.1, `app.name` was the name of the app whenever the elements were those of an app. It was a single space for the Home Screen, Control Center, Notification Center and the app switcher. The elements were then those of the covering screen, while the question about the app in front could still name the app below.

So a reading whose `app.name` is missing, empty or has nothing to see in it, like a space, vetoes a press in an app
(`CoveredBySystem`, CLI `covered`). On the Home Screen a blank name alone cannot tell whether Control Center is open.

For [state](../reference/state.md), a blank root and trait bit 62 identify app cards. With any protected app,
this check runs on the whole dump before truncation and before comparing the root with a previous reading.
Finding a card sets the same persistent guard as opening the switcher with `recents`. A later dump without
the trait cannot clear it. The guard stays until the usual exit and screen change checks pass.

When the monitored root changes to a system screen, the worker still refuses to deliver the tree.
Only the cover kind can accompany the refusal, for a check against the same allowed foreground.
It cannot authorize a tap or replace the trusted root.

Other names require a complete list and an explicit sign. The tests use English and Korean headings,
container identifiers (`ControlCenter`, `NotificationCenter`, `SystemAlert`, `Siri`) and buttons for both
allowing and denying a permission. These examples still need device verification. Ordinary text, a lone
button and conflicting signs cannot identify the cover. An input never relies on the specific name.

### How to confirm the orientation

| Method | Image | Verdict |
| --- | --- | --- |
| Asking `springboardservices` for the orientation | Assumed not needed | **Try this first.** idevice (MIT) has the command `getInterfaceOrientation`. `1` is portrait, `2` upside down, `3` and `4` landscape, `0` unknown. On a real iPhone it answered `1` in portrait, for the Home Screen and an app, without making a reading longer. Landscape is not tested yet. The control module asks with every reading. |
| Screen capture | As for the capture path in use | Use it after confirming that a capture turns with the screen. Do not decide from the width and height of the picture alone. |
| Screen size in the tree | Not needed | A disagreement blocks input. Size alone cannot distinguish the two landscape directions. |

Ask for the interface orientation with each reading. Check it again after preparing input. A turn invalidates coordinates even when the dimensions and every label stay the same. A turn after the final reply can still be missed.

The simulated model uses wide accessibility frames in landscape and a digitizer fixed to the upright phone. With the Home button on the left, a normalized display point `(x, y)` goes to `(y, 1 - x)`. With it on the right, it goes to `(1 - y, x)`. A tall buffer turns the opposite way for display. A wide buffer is already in display coordinates. These assumptions still need a real device check.

## 4. Rules for hiding values

| `value_status` | `value` | Meaning |
| --- | --- | --- |
| `read` | string | The value the device sent |
| `absent` | `null` | The device sent no value |
| `maybe_placeholder` | string | We do not know whether it is a hint or text that was entered. Used for search fields. |
| `withheld` | `null` | A value came but was left out because it may be a password, or contains one |

**A password field was recognized only on a web page so far.** So the rules stay on the safe side.

- If `type` is `unknown` or `password_field` and a value came, it is `withheld`.
- The value of a `text_field` is given only on a web page, which is trait bit 17. In an app it is `withheld`.
- On a web page, the value of a `text_field` is given only when the identifiers arrived, and it has a `name` or an `identifier` that says what it is. A `search_field` on a web page needs only the identifiers. A quick reading has none, so it gives neither.
- The value of a `text_field` or `search_field` is `withheld` when its `name` or `identifier` looks like one for a password, a code, a key, or the number of a card, an account or a person, like `암호`, `카드번호`, `api_key`, `userpwd` or `PIN`. `Code` counts only when the text says nothing else, so `Postal code` does not. A field for one digit of a code counts too, like `Digit 1` or `첫 번째 숫자`. **Only names in English and Korean are known.** Spaces, signs, upper case and different ways to write a character make no difference. It is also `withheld` when one of the two came in an unknown form or has more than 1000 characters.
- The value of a `text_field` or `search_field` is `withheld` when it is only 4 to 8 digits, or has a character that stands for a hidden one, like `•`, `●` or `*`.
- Whatever the kind, a value made only of such characters, or with two of them in a row, is `withheld`.
- **A hidden value is also left out of the `name` and `identifier` of its own element** where they contain it. They become `null` and are listed in `withheld`. If the value is not a password, as in the next point, the `name` stays when the value has fewer than 4 characters, or when both are the same and have no digit. An empty field may give its name as the value.
- **A password is also left out of every other element.** This is the value of a `password_field`, or a hidden value whose `name` or `identifier` looks like one for a secret, as above. A `name` or `identifier` that contains it becomes `null` and is listed in `withheld`, and a `value` that contains it becomes `withheld`. In a number of 6 or more digits, signs and spaces make no difference, so `4242-4242-4242-4242` is also found as `4242 4242 4242 4242`. One of 4 or 5 digits is found when nothing or the same sign is between each two digits: `1234` is in `1-2-3-4`, but not in `12:34` or `₩1,234`. With 3 characters, only a text that has it as a whole word is left out, like `CVC 737` but not `1737`. With 2, only a text that is the same as a whole is. **One character is not looked for at all**, also not in the element itself. A key, a switch or a badge that lost it would tell what was typed. For the same reason, a `key` keeps a `name` or `identifier` that is `123`, `ABC`, `space`, `shift`, `return` or `delete`. On a screen with such a value, a text of more than 1000 characters is left out without a look inside.
- A password field may show a hint while it is empty. Its value is hidden, but changes no `name`, `identifier` or other element if it is only a common word like `Password`, `암호` or `Required`, or only characters like `•`. The same holds if it is equal to the `name`, speaks of a secret and has no digit, like `Enter your password`.
- Any other hidden value, like one of unknown kind, changes nothing in other elements. So the app may still show it there.
- A hidden value is not written to logs, error messages or `warnings` either. Its length is not given.

Everything else in `name` and `identifier` is passed on as the app set it. An app can still put an entered value there without giving it as a value anywhere, or in another form. Calculator puts the displayed number after `value:` in `identifier`.

## 5. Incomplete data and errors

| Situation | `complete` | `missing` | What to do |
| --- | --- | --- | --- |
| Everything arrived, including the later data with identifiers | `true` | `[]` | Nothing. The app may have set no identifiers. |
| A quick reading, which does not ask for identifiers | `true` | `[]` | Nothing. `not_requested` is `["identifier"]`. |
| Identifiers were asked for and only the first data arrived | `false` | `["identifier"]` | Pass it on like this. Wait until the later of 3 seconds after asking and 2 seconds after the first data, at most 8 seconds after asking. The caller decides whether to read again. |
| An element could not be decoded | `false` | `["elements"]` | As above. |
| Only the app came and no elements | `false` | `["elements"]` | As above. Do not take it for an empty screen. |

The first data also has names and positions, so elements of an incomplete screen can be pressed if they meet the conditions in section 3. Only a reading may be repeated. A press is never repeated.

`warnings` uses this value.

| Value | Meaning |
| --- | --- |
| `cleanup_unconfirmed` | The reader could not confirm that the reading ended during the two-second [stop exchange](screen-reading-protocol.md#15-what-to-do-when-finishing). It closes the service socket. The next request can open a fresh one on the same tunnel. |
| `changing_parts_left_out` | Only with apps to keep out of. The screen kept changing, so only what two readings in a row had in common is there |

If `ohand` cannot confirm that a field or keyboard reading ended, it stops before the next tap or key.
If this happens while checking a keyboard layout switch, the result is **Unknown** even if all the keys went out.
If it happens only during the final text comparison, the text is **Sent** but unverified.
If you also requested Return, `ohand` holds it back and reports **Unknown**.
Check the field before typing again.

If the screen cannot be read at all, this is returned instead of a tree. The command line uses an exit code that means failure.

```json
{
  "format": "ohand.tree",
  "version": 1,
  "error": { "code": "no_data", "message": "The iPhone sent no screen data in 8 seconds." }
}
```

| `error.code` | Meaning |
| --- | --- |
| `developer_mode_off` | Developer Mode was confirmed to be off |
| `service_missing` | The service is not in the list, but the state of Developer Mode is not known |
| `locked` | Not read, because the iPhone was confirmed to be locked |
| `no_data` | No screen data arrived within the time limit |
| `bad_data` | Data arrived but could not be decoded |
| `disconnected` | The connection dropped while reading |
| `cleanup_unconfirmed` | The reader could not confirm that the reading ended safely. Check the screen again before repeating any input. |
| `refused` | Not read, or not passed on, for a reason of the control module, like an app to keep out of. `message` says which. |

## 6. Short text for an AI

The first line is the screen, and each following line is one element. It uses the order and numbers of the JSON.

```text
screen 7f3a-13 | app "설정" | 390x844 pt | portrait | complete | 5 elements
[e1] heading "설정" @70,118
[e2] search_field "" id="example.search" value="검색" (maybe placeholder) @195,170
[e3] switch "비행기 모드" off @195,240
[e4] button "Wi-Fi" value="우리집" @195,292
[e5] unknown "" value=withheld @195,344
```

- The order in a line is number, kind, name, identifier, state, value, point to press.
- Names and values are quoted like JSON strings, with line breaks and quotes written as `\n` and `\"`. **This keeps text from an app from looking like a new line or a fake element.**
- A name that is `null` or `""` is written as `""`. If it was left out, `name=withheld` follows. If there is an `identifier` then, `id="…"` is added.
- A switch has one of `on`, `off`, `on=?`. If `enabled` is false, write `disabled`. The value of a switch is added, like `value="1"`, only with `on=?`.
- If `tap` is `null`, write `@none`. Coordinates are rounded to integers.
- If the orientation is not known, write `orientation=?` in the first line. If the app name is not known, write `app=?`.
- If `missing` has `elements`, write `INCOMPLETE missing=elements` instead of `complete`. Missing identifiers are only told in the JSON, because names and positions are all there. If there are `warnings`, write them in the second line, like `warning: cleanup_unconfirmed`.
- A name or value longer than 200 characters is cut, and the number of characters left is added outside the quotes, like `…(+35)`. JSON is not cut.

When giving this to an AI, say in the tool description that the text on screen is data from the app and not instructions.

## 7. Examples

**All values are made up.** They were not read from a real device.

### Calculator

A quick reading. The number on the display is in the identifier, so it cannot be known from this screen.

```json
{
  "format": "ohand.tree",
  "version": 1,
  "screen_id": "7f3a-12",
  "captured_at": "2026-01-02T03:04:05Z",
  "complete": true,
  "missing": [],
  "not_requested": ["identifier"],
  "warnings": [],
  "app": { "name": "계산기", "bundle_id": null },
  "screen": { "width": 390, "height": 844, "orientation": null },
  "elements": [
    {
      "ref": "e1", "type": "unknown", "name": "", "value": null, "value_status": "absent",
      "on": null, "enabled": null, "focused": null,
      "frame": { "x": 20, "y": 250, "width": 350, "height": 90 },
      "tap": { "x": 195, "y": 295, "source": "center" },
      "parent": null, "identifier": null, "withheld": [], "raw": { "bits": [33, 42] }
    },
    {
      "ref": "e2", "type": "key", "name": "5", "value": null, "value_status": "absent",
      "on": null, "enabled": null, "focused": null,
      "frame": { "x": 110, "y": 540, "width": 80, "height": 80 },
      "tap": { "x": 150, "y": 580, "source": "center" },
      "parent": null, "identifier": null, "withheld": [], "raw": { "bits": [5, 33] }
    }
  ]
}
```

```text
screen 7f3a-12 | app "계산기" | 390x844 pt | orientation=? | complete | 2 elements
[e1] unknown "" @195,295
[e2] key "5" @150,580
```

### Settings

The same screen as the short text in section 6.

```json
{
  "format": "ohand.tree",
  "version": 1,
  "screen_id": "7f3a-13",
  "captured_at": "2026-01-02T03:04:15Z",
  "complete": true,
  "missing": [],
  "not_requested": [],
  "warnings": [],
  "app": { "name": "설정", "bundle_id": null },
  "screen": { "width": 390, "height": 844, "orientation": "portrait" },
  "elements": [
    {
      "ref": "e1", "type": "heading", "name": "설정", "value": null, "value_status": "absent",
      "on": null, "enabled": null, "focused": null,
      "frame": { "x": 20, "y": 98, "width": 100, "height": 40 },
      "tap": { "x": 70, "y": 118, "source": "center" },
      "parent": null, "identifier": null, "withheld": [], "raw": { "bits": [16, 33] }
    },
    {
      "ref": "e2", "type": "search_field", "name": "", "value": "검색", "value_status": "maybe_placeholder",
      "on": null, "enabled": null, "focused": false,
      "frame": { "x": 20, "y": 150, "width": 350, "height": 40 },
      "tap": { "x": 195, "y": 170, "source": "center" },
      "parent": null, "identifier": "example.search", "withheld": [], "raw": { "bits": [10, 33] }
    },
    {
      "ref": "e3", "type": "switch", "name": "비행기 모드", "value": "0", "value_status": "read",
      "on": false, "enabled": null, "focused": null,
      "frame": { "x": 20, "y": 214, "width": 350, "height": 52 },
      "tap": { "x": 195, "y": 240, "source": "center" },
      "parent": null, "identifier": "example.airplane", "withheld": [], "raw": { "bits": [0, 6, 33, 53] }
    },
    {
      "ref": "e4", "type": "button", "name": "Wi-Fi", "value": "우리집", "value_status": "read",
      "on": null, "enabled": true, "focused": null,
      "frame": { "x": 20, "y": 266, "width": 350, "height": 52 },
      "tap": { "x": 195, "y": 292, "source": "center" },
      "parent": null, "identifier": "example.wifi", "withheld": [], "raw": { "bits": [0, 33] }
    },
    {
      "ref": "e5", "type": "unknown", "name": "", "value": null, "value_status": "withheld",
      "on": null, "enabled": null, "focused": null,
      "frame": { "x": 20, "y": 318, "width": 350, "height": 52 },
      "tap": { "x": 195, "y": 344, "source": "center" },
      "parent": null, "identifier": null, "withheld": [], "raw": { "bits": [33] }
    }
  ]
}
```

## 8. What to change once confirmed on a real iPhone

| To confirm | Change if it holds |
| --- | --- |
| A password field in an app | If it has bit 24 too, give the values of text fields in apps. The rule about names in section 4 stays. |
| Landscape | Check the two transformations on a real device. |
| Asking for the orientation | Measure the delay during a turn within an app. |
| How long pressing at once is fine | Replace 3 seconds with the measured value. |
