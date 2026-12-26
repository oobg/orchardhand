# Accessibility check

Finds buttons and pictures without a name or with one that says nothing or does not fit the text on it, small touch areas, names that are used twice and jumps in the reading order on the iPhone screen that is open now. It only reads, and changes nothing on the iPhone.

```sh
ohand open com.example.shop
ohand check          # or ohand check --json
```

> **The [picture check](observations.md#pictures-in-safari) was tried on one Safari page on an iPhone.** It needs Developer Mode, and does not work with a runner or on the Home Screen.

## What it finds

| Rule | Level | When |
| --- | --- | --- |
| `no_name` | Possible problem | A control has a name that is empty or has only characters that cannot be seen. [WCAG 4.1.2](https://www.w3.org/WAI/WCAG22/Understanding/name-role-value.html) |
| `small_target` | Possible problem | The shorter side is under 28 points, [Apple's minimum](https://developer.apple.com/design/human-interface-guidelines/accessibility) |
| `small_target` | To confirm | The same for a link. One inside of a text is as high as its line, which is fine |
| `same_name` | To confirm | Several controls have the same name. Often fine, as with "Delete" in a list |
| `picture_without_name` | To confirm | A picture has an empty name. It may be only for looks, and then it should be hidden from screen readers. [WCAG 1.1.1](https://www.w3.org/WAI/WCAG22/Understanding/non-text-content.html) |
| `unclear_name` | To confirm | The name of a control or picture seems to say nothing: only its kind, as in "Button 3", or the name of a file, as in `ic_close`. [WCAG 2.4.6](https://www.w3.org/WAI/WCAG22/Understanding/headings-and-labels.html) |
| `reading_order` | To confirm | Something is read after an element that is further down. [WCAG 1.3.2](https://www.w3.org/WAI/WCAG22/Understanding/meaningful-sequence.html) |
| `text_not_in_name` | To confirm | A text lies on a control, and the name of the control does not have it. Somebody who controls the iPhone by voice says what they see. [WCAG 2.5.3](https://www.w3.org/WAI/WCAG22/Understanding/label-in-name.html) |
| `state_not_told` | To confirm | The iPhone sent no value for a switch, or for something that can be turned up and down. So a screen reader may not say how it is set. [WCAG 4.1.2](https://www.w3.org/WAI/WCAG22/Understanding/name-role-value.html) |
| `small_target` | Recommendation | The shorter side is under 44 points, Apple's default size |

Controls are buttons, switches, links, keys, fields, sliders and tabs. A picture that lies within one of them, other than a key, is left out, because it is read together with it. The iPhone does not say what belongs together, so this goes by the place. A picture is known only when the app marks it as one. On the Safari test page, omitting `alt` gave a picture with an empty name. With `alt=""`, we could not match a separate picture to check. The size is the one the iPhone reports, and the real touch area can differ.

Many apps do not send the text on a button as an element of its own. Then `text_not_in_name` finds nothing, and that does
not mean that the name fits. Numbers alone, controls with more than three texts and rows with another control in them are
left out.

The reading order is the order in which the iPhone sends the elements. That should be the order of VoiceOver, but nobody
has compared the two in many apps. The start of a second column is not reported. In Hebrew, Arabic and similar
languages, that is the one on the left. Something that is read too early or too late within a row is not found. What is
not on the screen, such as the rest of a list, is left out.

## Output

The plain text is made for listening: the result first, then one thing per line, the most serious first. Each line says what
is wrong before it says where. There are no tables or signs. The first line also says how many elements were not fully judged,
and when there are no buttons or fields. Findings that would sound the same share a line, as in "18 possible problems in 3
lines". After three elements, a line only says how many more there are.

```text
"Shop", 6 elements. 2 possible problems, 1 to confirm, 1 recommendation.
1. Possible problem. Button without a name. Give it a name that says what it does. WCAG 4.1.2. Where: e5 at the top right, 350 across and 80 down.
2. Possible problem. Button is small, 24 by 24 points. Apple's minimum is 28 by 28. Where: e6 at the bottom left, 40 across and 700 down.
3. To confirm. Button is read after something further down. Does this order make sense by ear? Where: e2 at the top left, 40 across and 80 down. It comes right after e1 at the bottom, 195 across and 800 down.
4. Recommendation. Button is small, 40 by 44 points. Apple recommends 44 by 44. Where: e2 at the top left, 40 across and 80 down.
Not checked: contrast, cut-off text, pictures that the iPhone does not mark as pictures, whether names that look fine make sense, elements that a screen reader does not get, states that are only shown, such as selected or wrong, where a screen reader goes when something opens.
Names are left out, because they can be private.
```

The numbers are points from the top left. To see the name, look for the same place in
[`ohand screen`](cli.md#read-the-screen), as long as the screen has not changed. It is written like `@350,80` there.

The JSON (`ohand.check`, version 1) has the same in `findings`, `not_judged` and `not_checked`, without sentences and with every element. `controls` is how many
of the `elements` can be tapped. `pictures` is how many pictures were judged. With 0 for both, only the reading order was checked. If the screen could not be checked, the answer has a `reason` like that of any other command. The exit code says whether the check ran, not whether it found something.

The library function `orchardhand::check::check` checks a [screen tree](spec/screen-tree-format.md) that you already
have. Its report has the names, unless you call `without_names`.

Both show characters that cannot be seen, such as zero-width spaces and marks that change the reading direction, as `\u` escapes. Some of them are normal: `\u{200d}` and `\u{fe0f}` belong to many emoji.

## Save a report to pass on

```sh
ohand check --save report.html
```

| File | What it is |
| --- | --- |
| `.txt` | Text, one thing per line |
| `.html` | A table with headings for its rows and columns, which screen readers can say |
| `.md` | A bug report in Markdown, with steps to repeat it. Fill in how to get to the screen |
| `.json`, or anything else | For `--compare` and for programs |

The most serious comes first. Each one says where it is, what can happen to a person, how to fix it, the closest WCAG rule
with a link, and whether a person has to judge it. For small touch areas, WCAG asks for less than Apple does. The end says
what was not checked. There are no names from the screen in any of them, but the name and bundle ID of the app, its screen
size and the time.

## Compare with an earlier version

```sh
ohand check --save before.json       # refuses a file that is there already
ohand check --compare before.json    # later, on the same screen
```

```text
"Shop", compared with the report of 2026-01-02. 1 new, 1 still there, 1 not found any more.
1. New. Possible problem. Button without a name. Give it a name that says what it does. WCAG 4.1.2. Where: e3 at the bottom, 195 across and 700 down.
2. Still there. Possible problem. Button is small, 20 by 20 points. Apple's minimum is 28 by 28. Where: e2 on the left, 40 across and 300 down.
3. Not found any more. Possible problem. Button is small, 20 by 20 points. Apple's minimum is 28 by 28. Where: e3 on the right, 350 across and 400 down.
New can also mean that it was outside the screen or not judged before.
Not found any more can mean fixed, outside the screen, or not judged this time.
```

- **The saved file has no names and no text from the screen**, only kinds, sizes and places. It has the name and bundle ID of the
  app and the time. Only your user can read it on macOS and Linux.
- So things are matched by kind, size and place. Something that moved up or down is found again, but not when it also moved
  sideways or changed its size. Then it is once "new" and once "not found any more". Two alike things can be mixed up.
- Open the same screen in the same state, scrolled to the same place. Nothing can tell whether it is the same screen.
- Reports about different apps, screen sizes or versions of the report are not compared, and neither is one where part of the
  screen did not arrive.
- `--json` prints `ohand.check_comparison` with `new`, `still_there` and `not_found`.
- The first line also says how many elements were not fully judged before and now, and how many buttons and fields there were,
  if that changed. If many are gone, "not found any more" does not mean much.

## What it does not say

- **Nothing found does not mean that the app is easy to use.** Contrast, cut-off text, pictures that the iPhone does not mark as pictures, whether names that look fine make sense, elements missing from the tree, states that are only shown and where a screen reader goes when something opens are never checked, and every report says so. A button called "Next" that goes back is not found.
- **What the iPhone did not send is not judged.** `not_judged` lists elements without a known type, name or size, and where they are. A name that the tree left out, because it may have something secret in it, is there as `name_withheld`. Fields with an empty name are there too, and keys are not measured. If part of the screen did not arrive, nothing on it is judged.

## Private data

- **`ohand check` shows no names from the screen**, because a button can be called like a message or a person. Only the
  name of the app is there. The next points about names are for the library function.
- Values and identifiers are never read, so what someone typed into a field cannot appear. An app that puts typed text into a *name* still shows it, except in a password field.
- A password field, or any element whose value the tree withholds, appears only as its type and number. So does a field that does not clearly say what happened to its value.
- Other elements with the same name appear that way too. From 4 characters on, so do those whose name contains it or is part of it. Upper case, spaces (also between letters), characters that cannot be seen and other ways to write the same character make no difference. This can hide a harmless name, such as "Forgot password?" next to a field called "Password".
- Next to such a field, a name with more than 1,000 characters is left out too. If the field itself has one, no name is shown.
- A protected app is refused, and so is a tree without a usable `app.bundle_id`, because it could be a protected one. The refusal names no app.
- An entry in the list of protected apps that is not a bundle ID is refused too, because it could never match. Spaces around it do not matter.
