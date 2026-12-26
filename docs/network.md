# Network activity of a Safari tab

Lists the tabs that are open in Safari on the iPhone, and what one of them sends and receives. It only listens: it never loads, changes or pauses a page.

> **Not tried on a real iPhone.** It was made from the [protocol description](spec/web-inspector-protocol.md) and tested with a pretend iPhone.

## Before you start

- On the iPhone, its owner turns on Settings > Apps > Safari > Advanced > Web Inspector. `ohand` never does that.
- Open Safari on the iPhone, and close Safari's inspector on a Mac. Only one inspector can read a tab. A page can also forbid inspection, and then it stays silent too.
- Save the iPhone once with [`ohand use`](cli.md#set-up).

## Use

```sh
ohand net tabs          # which tabs are open, with their numbers
ohand net listen 3      # listen to tab 3 for 20 seconds
ohand net show 2        # all about request 2
ohand net show --tap Pay   # what was called after the tap on "Pay"
ohand net report           # print a bug report in Markdown
ohand net save bug.html    # save it to pass it on
ohand net compare before.json   # what is different from an earlier recording
```

**Load the page on the iPhone when `listen` says so.** What came before is not reported. Other commands work meanwhile, so an agent can tap while it listens. Ctrl-C ends it early and still shows the result.

While waiting for outstanding replies, the recorder ignores new requests and page targets. If Safari closes or the connection is lost, the result can include only the part received so far. If the owner takes control and gives it back, start a new command. The old request cannot resume. When the recorder notices that the owner took control or protected Safari, it discards the result and only tries to release the tab.

| Option of `listen` | Meaning |
| --- | --- |
| `--seconds <N>` | How long, up to 600. Default 20 |
| `--body <TEXT>` | Also read the bodies of requests whose address contains this, such as `/api/cart`. Can be repeated |
| `--cookies` | Also list the cookies of the page |
| `--keep <MINUTES>` | How long `show`, `report`, `save` and `compare` can use it. Default 60, and 0 keeps nothing |

`tabs`, `listen` and `show` print JSON with `--json` (`ohand.net`, version 1).

## Output

One request is one line. First a summary, then what failed, then what was slow (1 second or more), then the others. Each request comes once, and its number tells the order.

```text
Tab "Shop", 20 seconds. 3 requests: 1 failed, 1 more slow, 0 not finished. The slowest took 1.4 seconds.
Failed:
3. POST shop.example/api/cart: 500 server error, 210 milliseconds, under 1 KB.
Slow, 1 second or more:
2. GET shop.example/api/items: 200 OK, 1.4 seconds, 48.1 KB.
The others, in order:
1. GET shop.example/: 200 OK, 480 milliseconds, 12.4 KB.
```

The lines leave out `https://` and what comes after the path. `ohand net show 3` has the whole address, the headers and the bodies:

```text
Request 3 of 3.
Method: POST
Address: https://shop.example/api/cart?id=[hidden 1, 1 to 15 characters]
Result: 500 server error
Time: 210 milliseconds
Received: under 1 KB
```

- **"No network events received" does not mean that there were no requests.** Load the page again while it listens.
- When a tab moves to another process of Safari, often on the way to another site, its first requests can be missing. A note says so.
- 2,000 requests are kept, with 100 headers each way. Messages over 16 MB are dropped. Notes say what is missing.
- The messages between the computer and the iPhone are partly a guess, and what others reported about them counts as not confirmed. Names that are not known are listed at the end, without their contents, and stop nothing.

## What a tap called

Tap with `ohand` while it listens, for example `ohand tap --name Pay` in a second terminal. The recording then lists the taps with their numbers, and `ohand net show --tap Pay` or `--tap 1` answers what came after one:

```text
Tap 1, "Pay", 6.2 seconds after listening began: 2 requests, 1 failed.
Failed:
5. POST shop.example/api/pay: 500 server error, 210 milliseconds, under 1 KB. Sent 120 milliseconds after the tap.
The others, in order:
4. GET shop.example/api/cart: 200 OK, 90 milliseconds, 2.1 KB. Sent 80 milliseconds after the tap.
Requests are tied to a tap by their time only. The page may have sent them anyway.
```

- A request belongs to the last tap before it, up to 5 seconds later, or from 0.1 seconds before the finger was lifted. A redirect stays with its first request. After a swipe, a typed text or another command that is no tap, requests belong to no tap.
- **Only taps by `ohand` in Safari are known,** not those by hand.
- A name is kept only if it is a common word such as "Pay", "Search" or "결제". Any other could be the name of a person. Such a tap, a tap on a place and a tap in a batch have only their number.

## Report a problem

Run `ohand net report` to print a Markdown report from the last recording, or `ohand net save bug.md` to write it to a new file. Both hide the same information as [other saved files](#save). Check names before sharing.

The summary and failed requests come first. The steps show the tab address and the taps by `ohand` in order. Add any actions by hand, missing names and what you expected to happen. Keep private values out of the report. The details list every request in order, with the preceding tap number when known.

## Save

`ohand net save FILE` writes the last recording to a new file. The end of its name says how:

| File | For |
| --- | --- |
| `.md` | The same Markdown as `ohand net report` |
| `.txt` | The same text as `ohand net show` |
| `.html` | A page with one table. Its rows and columns have headings, so a screen reader can say where it is |
| `.har` | Developer tools that open HAR files. Times are when `ohand` heard of a request. Unknown sizes are 0 or -1 |
| `.json` | `ohand net compare` |

These files hide more than the screen does:

- **Of a path, only common words are shown,** such as `api`, `cart` or `v2`. Every other part is `[hidden]`, because a random token looks like any other unknown word. So names of products and people are hidden too.
- Cookies and the title of the page are left out. Values are only `[hidden]`, without a number or a length.
- **Names in a query, a body or a header, and names of servers, are still there** unless they look like a token. Read a file before you pass it on.
- Only your user can read the file. It stays until you delete it.

## Compare

```sh
ohand net listen 3
ohand net save before.json
ohand net listen 3               # the same steps again
ohand net compare before.json
```

```text
1 with another result, 1 new, 0 missing, 1 slower, 0 called more or less often, 6 the same.
Another result:
POST shop.example/api/pay: before 200 OK, now 500 server error.
New:
GET shop.example/api/coupon: 200 OK, 90 milliseconds.
Slower:
GET shop.example/api/items: before 300 milliseconds, now 1.4 seconds.
```

- Requests are the same when the method, the server and the path as it is saved are the same. The query does not count, and two paths that differ only in a hidden part count as one.
- Slower means at least 200 milliseconds more and half as long again. Of several calls, the middle time counts.
- 304 counts as 200, since the page gets the same. Requests that had not ended have no result.
- With a second file, it compares those two. `--json` prints JSON (`ohand.net.compare`, version 1).

## Private data

- **Values are hidden as soon as they arrive, and there is no option to show them.** Equal values get the same number within one run, so a session that changed can be noticed. This holds only for what one page sends to one server, until the page is opened again. The same value elsewhere gets another number. Of the length only a range is shown, such as 16 to 31 characters.
- Addresses keep the server, the path and the names in the query. Parts of the path that look like a token, a number of a person or an email address are hidden, and so is what comes after a word such as `reset`, `login` or `token`, in the same part or the next ones. A few common words, such as `list` or `status`, are still shown there. The same goes for addresses in titles. Titles also lose numbers of four or more digits, except in a whole date, and what looks like a token.
- **A random token in a path can still be shown,** in full or in part, also a long one, when nothing before it says what it is. Files from `ohand net save` hide it.
- The size of an answer is shown from 1 KB on. Smaller ones are only "under 1 KB", since a short answer can be a single token. The size of a sent body is never shown.
- Headers and cookies keep their names, unless a name looks like an email address or a token. Only harmless headers, such as `Content-Type`, keep their value, and `Date` and `Expires` only when it is a date.
- Cookies are listed with `--cookies`: name, server, path, expiry, `Secure`, `HttpOnly` and `SameSite`.
- `--body` shows the names in a JSON or form body and the kinds of the values, for up to 20 bodies of at most 1 MB. Other bodies are not shown.
- **Titles, paths and names can still say something private,** such as a person's name used as a path. Read a report before you share it.
- **When the owner protects Safari (`com.apple.mobilesafari`) or takes control, listening ends at once,** and nothing that was heard is shown or kept. `ohand` looks 10 times a second. `show`, `save` and `compare` are refused then too.
- The last recording is a file in the `ohand` folder that only your user can read. It holds no hidden values. The next `ohand net` after its time deletes it, or the process in the background if it runs. A new recording replaces it, and protecting Safari removes it at the next `ohand net`.
