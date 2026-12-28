# Screen elements

This page covers the [optional runner](../guides/runner.md) and Rust module.
For the standard host connection, see [`ohand screen`](../cli.md#read-the-screen).
[Verification notes](../contributors/verification.md) distinguish device observations from simulated results.

## Output of `ohand screen` with a runner

```text
0.500 0.143 StaticText "Settings"
0.500 0.310 Button "Wi-Fi"
```

Each line is one visible element with text: the middle as fractions of the screen, the kind and the text in quotes. Pass
the two numbers to `ohand tap`. The runner supplies the element kind. The lines above are made up.

## Elements in the Rust module

`Control::look` returns a `Screen` with the app in front, the size in points and a list of `Element`:

| Field | Meaning |
| --- | --- |
| `kind` | `Application`, `Button`, `Switch`, `Field`, `Text`, `Image`, `Link`, `Cell`, `Alert`, `Key` or `Other` |
| `name`, `value`, `id` | Text from the app. `None` when the iPhone did not say |
| `frame` | Position and size, in fractions of the screen |
| `visible` | False when it is scrolled off screen |
| `enabled` | `None` when the iPhone did not say |
| `focused` | Has the keyboard |
| `secure` | Hides what is typed, like a password field |
| `parent` | Index of the element around it |

`Screen::covered` says whether something like Control Center covers the app. `None` means that the reading cannot tell.

## Choose an element

A `Selector` finds elements. Every condition you give has to hold.

| Condition | Matches |
| --- | --- |
| `name`, `value` | `Text::Is` for the exact text, `Text::Has` for a part, `Text::Like` for a regular expression |
| `kind`, `id` | Exactly this kind or identifier |
| `mark` | One element of one reading. It is refused once the screen has been read again |
| `within` | Only inside elements that match another selector |
| `nth` | Which one of several, counted from 1 |

When several elements match and `nth` is missing, nothing is tapped and the [reason](results.md) lists the candidates. A
button and its own text count as one.

`ohand screen --json` prints them in the [screen tree format](../spec/screen-tree-format.md).
