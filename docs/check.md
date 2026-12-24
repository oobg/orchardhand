# Accessibility check

Finds buttons without a name, small touch areas and names that are used twice on one iPhone screen. It checks a [screen tree](spec/screen-tree-format.md) and never touches the iPhone.

> **Not a command yet.** `orchardhand::check` is a library function until `ohand` can read the screen. So far it has only seen made-up screens.

## What it finds

| Rule | Level | When |
| --- | --- | --- |
| `no_name` | Possible problem | A control has a name that is empty or has only characters that cannot be seen. [WCAG 4.1.2](https://www.w3.org/WAI/WCAG22/Understanding/name-role-value.html) |
| `small_target` | Possible problem | The shorter side is under 28 points, [Apple's minimum](https://developer.apple.com/design/human-interface-guidelines/accessibility) |
| `same_name` | To confirm | Several controls have the same name. Often fine, as with "Delete" in a list |
| `small_target` | Recommendation | The shorter side is under 44 points, Apple's default size |

Controls are buttons, switches, links, keys, fields, sliders and tabs. The size is the one the iPhone reports, and the real touch area can differ.

## Output

The plain text has one thing per line, the result first. Names are shown as they are on the screen.

```text
"Shop", 6 elements. 2 possible problems, 1 to confirm, 1 recommendation.
1. Possible problem. Button without a name, e5. Give it a name that says what it does. WCAG 4.1.2.
2. Possible problem. Button "Less", e6. Small, 24 by 24 points. Apple's minimum is 28 by 28.
3. To confirm. 2 elements are called "삭제", e3, e4. Can they be told apart by ear?
4. Recommendation. Button "Help", e2. Small, 40 by 44 points. Apple recommends 44 by 44.
Not checked: contrast, cut-off text, pictures without a description, elements that a screen reader does not get.
```

The JSON (`ohand.check`, version 1) has the same in `findings`, `not_judged` and `not_checked`, without sentences.

Both show characters that cannot be seen, such as zero-width spaces and marks that change the reading direction, as `\u` escapes. Some of them are normal: `\u{200d}` and `\u{fe0f}` belong to many emoji.

## What it does not say

- **Nothing found does not mean that the app is easy to use.** Contrast, cut-off text, pictures without a description and elements missing from the tree are never checked, and every report says so.
- **What the iPhone did not send is not judged.** `not_judged` lists elements without a known type, name or size. Fields with an empty name are there too, and keys are not measured. If part of the screen did not arrive, nothing on it is judged.

## Private data

- Values and identifiers are never read, so what someone typed into a field cannot appear. An app that puts typed text into a *name* still shows it, except in a password field.
- A password field, or any element whose value the tree withholds, appears only as its type and number. So does a field that does not clearly say what happened to its value.
- Other elements with the same name appear that way too. From 4 characters on, so do those whose name contains it or is part of it. Upper case, spaces (also between letters), characters that cannot be seen and other ways to write the same character make no difference. This can hide a harmless name, such as "Forgot password?" next to a field called "Password".
- Next to such a field, a name with more than 1,000 characters is left out too. If the field itself has one, no name is shown.
- A protected app is refused, and so is a tree without a usable `app.bundle_id`, because it could be a protected one. The refusal names no app.
- An entry in the list of protected apps that is not a bundle ID is refused too, because it could never match. Spaces around it do not matter.
