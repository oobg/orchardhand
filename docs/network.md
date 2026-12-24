# Network activity of a Safari tab

Lists the tabs that are open in Safari on the iPhone, and what one of them sends and receives. It only listens: it never loads, changes or pauses a page.

> **Not a command yet, and not tried on a real iPhone.** It is the library module `orchardhand::network` with an example, made from the [protocol description](spec/web-inspector-protocol.md).

## Before you start

- On the iPhone, its owner turns on Settings > Apps > Safari > Advanced > Web Inspector. `ohand` never does that.
- Open Safari on the iPhone, and close Safari's inspector on a Mac. Only one inspector can read a tab. A page can also forbid inspection, and then it stays silent too.

## Use

```sh
export OHAND_HOST=<Tailscale address> OHAND_PAIRING_FILE=<file>
cargo run --example network
cargo run --example network -- 3 --seconds 30 --cookies --body /api/cart
```

The first run lists the tabs, the second one listens to tab 3. **Load the page on the iPhone while it listens.** What came before is not reported.

## Output

The plain text has one thing per line: a summary, what failed, what was slow (1 second or more), then every request in order.

```text
Tab "Shop", 30 seconds. 2 requests: 1 failed, 0 slow, 0 not finished.
Failed:
2. POST https://shop.example/api/cart?id=[hidden 1, 1 to 15 characters]: 500 server error, 210 milliseconds, under 1 KB.
All, in order:
1. GET https://shop.example/: 200 OK, 480 milliseconds, 12.4 KB.
2. POST https://shop.example/api/cart?id=[hidden 1, 1 to 15 characters]: 500 server error, 210 milliseconds, under 1 KB.
```

`--json` (`ohand.net`, version 1) has the same and the headers.

- **"No network events received" does not mean that there were no requests.** Load the page again while it listens.
- When a tab moves to another process of Safari, often on the way to another site, its first requests can be missing. A note says so.
- 2,000 requests are kept, with 100 headers each way. Messages over 16 MB are dropped. Notes say what is missing.
- The messages between the computer and the iPhone are partly a guess, and what others reported about them counts as not confirmed. Names that are not known are listed at the end, without their contents, and stop nothing.

## Private data

- **Values are hidden as soon as they arrive, and there is no option to show them.** Equal values get the same number within one run, so a session that changed can be noticed. This holds only for what pages of one site send to one server. The same value elsewhere gets another number. Of the length only a range is shown, such as 16 to 31 characters.
- Addresses keep the server, the path and the names in the query. Parts of the path that look like a token, a number of a person or an email address are hidden, and so is everything after a part such as `reset` or `token`. The same goes for addresses in titles.
- **A random token in a path can still be shown,** in full or in part, also a long one, when nothing before it says what it is.
- The size of an answer is shown from 1 KB on. Smaller ones are only "under 1 KB", since a short answer can be a single token. The size of a sent body is never shown.
- Headers and cookies keep their names, unless a name looks like an email address or a token. Only harmless headers, such as `Content-Type`, keep their value, and `Date` and `Expires` only when it is a date.
- Cookies are listed with `--cookies`: name, server, path, expiry, `Secure`, `HttpOnly` and `SameSite`.
- `--body` shows the names in a JSON or form body and the kinds of the values, for up to 20 bodies of at most 1 MB. Other bodies are not shown.
- **Titles, paths and names can still say something private,** such as a person's name used as a path. Read a report before you share it.
- When the owner protects Safari (`com.apple.mobilesafari`) or has taken control, nothing is read. **The example checks this only once, when it starts.** What the owner changes later does not stop it. Press Ctrl-C.
