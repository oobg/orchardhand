# Reading the elements on an iPhone's screen: protocol

**Reading the screen is built on `remoteAXService`, an Apple service that sends the whole screen at once.** On a real iPhone we read texts, kinds and positions of Calculator and the first screen of Settings within 2 seconds of asking. **Developer Mode has to be on, but the developer image was not needed.**

To implement it, follow section 1, and see section 4 for the byte format of the messages.

1. If this service is not in the RSD list, tell the user to turn on Developer Mode. This is an extra feature for people who have Developer Mode on.
2. Send the notice of supported capabilities first, then ask for the screen (section 1.1).
3. **Always send "off" when finishing, and wait for an answer or for the connection to close** (section 1.5).
4. Return values that could not be confirmed as `unknown`. Do not fill in false or an empty rectangle.
5. Do not build tapping on this protocol. Pressing elements through Apple's accessibility service was tried five times without the image and once with it, and never worked. One attempt whose result could not be read is not counted (section 9.2).

| Item | State |
| --- | --- |
| Text, buttons, keyboard keys, headings | Confirmed |
| Position | Read. It matched the screen size and the layout of the buttons. We did not press there to check. |
| Switch that is off | Confirmed. One, Airplane Mode |
| Switch that is on | **Not checked** |
| Search field | Confirmed. One, in Settings |
| Ordinary input field | **Not checked** |
| Green border while reading | Checked once while reading Calculator, and not seen. While reading Settings, **not checked** |
| Landscape, iPad, locked screen, USB | **Not checked** |

Research and tests were done on 2026-12-24. They used one iPhone, and the iOS version was not queried. The test conditions are in section 9.

## 1. Reading the whole screen

The service is named `com.apple.accessibility.axAuditDaemon.remoteAXService`. It sends the elements of the screen in front as one block.

[D3] identifies results from our iPhone. Section 2 distinguishes observations from historical reports.

### 1.1 Order of connecting and reading

| Step | What to do |
| --- | --- |
| 1 | Open a trusted tunnel to a paired device and get the RSD list. Do the RSD handshake only once per tunnel (section 3.2). |
| 2 | Find the port of this service in the list and connect. The name has no `.shim.remote`. Use DTX messages right away, without `RSDCheckin`, lockdown or TLS. |
| 3 | Send `_notifyOfPublishedCapabilities:`. The argument is a dictionary in which `com.apple.private.DTXConnection` is 1. |
| 4 | Send `clientNeedsAccessibility:` with true. |
| 5 | Decode the data every time `processDataFromRemoteDevice:` arrives (section 1.2). Stop at the first screen data if identifiers are not needed, or at the data with identifiers if they are. If the data with identifiers does not arrive in time, clean up with step 6 and **only read again** (section 1.6). |
| 6 | Send `clientNeedsAccessibility:` with false and wait (section 1.5). |
| 7 | Use a new service connection for each reading in the same tunnel. Step 2 can run in advance (section 1.5). |

Reading worked in this order. [D3] Steps 3 and 4 were sent with "reply needed" 0, step 6 with 1. All use channel 0, and the arguments are made as archived objects only, without the wrapping of section 4.3.

**Do not leave out step 3.** In one attempt without step 3, no data came for 8 seconds, and after sending it every reading worked. [D3] It is still possible that this failed because it was the first attempt right after a restart. Historical reports disagree on the greeting. [M1] [Q1] [R1] [T1]

The device sent `hostAPIVersion` without arguments once per connection. Reading worked without returning a value. [D3] Messages that need a reply get the acknowledgment of section 4.2.

### 1.2 Decoding the screen data

The argument of `processDataFromRemoteDevice:` is one byte string. Decode it as an `NSKeyedArchiver` binary plist, and **if the result is again a byte string, decode it once more.** [Q1] [D3]

This gives the following structure. [D3]

```text
AXPTranslatorResponse
└─ resultData: dictionary
   ├─ treeDumpType: string
   └─ treeDump: list of AXPTranslatorResponse
      └─ resultData: dictionary keyed by attribute number, or another object
```

- An entry of `treeDump` whose `resultData` is a **dictionary with only integer keys** is an element on screen. In Calculator that was 24 of 170. Skip the rest. On an iPhone 13 Pro Max with iOS 27.2.1, the further data also had one more such dictionary for every element, in which every value was true or false. Those are no elements either.
- The first element is the app itself. Its name is the app name and its position is the whole screen. This held on both screens.
- Data without `treeDump` may be a notice that the screen is changing. [Q1] Do not treat it as an error but wait for the next data.

The screen data came twice. [D3]

| Data | Contents | Size |
| --- | --- | --- |
| First data | Name, value, position, traits | 23 to 33KB |
| Further data | The contents of the first data and identifiers | 73 to 126KB |

The Home Screen is reported to be about 500KB because of the icon pictures. [Q1] Large and fragmented messages have to be accepted.

### 1.3 Values of an element

| Number | Meaning | Format |
| --- | --- | --- |
| 3 (33) | Name | String. It may also come as an attributed string object. [Q1] |
| 53 (64) | Value | String. Elements without a value do not have this number. |
| 77 | Traits | 64-bit integer of combined bits |
| 21 (43, 48) | Position | `NSValue` object. `NS.rectval` holds the string `{{x, y}, {width, height}}`. |
| 25 | Identifier | String. Only in the further data, and some elements have none. |
| 1 (112) | Point to press [Q1] | `NSValue` object. `NS.pointval` |
| 60 | Element number | Dictionary. `ElementData` is 20 bytes. |
| 8, 9 | Child elements [Q1] | Reported to have gaps. Do not use them instead of the full list. |
| 62 | Picture [Q1] | Discard. |

Numbers in parentheses are reported to have the same meaning. [Q1] Numbers 3, 21, 25, 53, 60 and 77 were also confirmed on a real iPhone. [D3] [D4] The numbers are said to be able to differ in other iOS versions. [H1] Ignore unknown numbers.

**Positions** are in points, with the origin at the top left of the screen. The whole screen of the tested iPhone came as `420x912`. [D3] Elements inside a Home Screen widget may be relative to the widget. [S1] We do not know what landscape refers to.

The **kind** is judged from the bits of number 77. It does not depend on the language of the device.

| Bit value | Meaning | How certain |
| --- | --- | --- |
| 1 | Button | Observed [D3] |
| 32 | Keyboard key. The digits and operators of Calculator | Observed [D3] |
| 64 | Text | Observed [D3] |
| 1024 | Search field | Observed [D3] |
| 65536 | Heading | Observed [D3] |
| 2 to the power of 53 | Switch. This bit is not in Apple's documentation. | Observed [D3]. Only on Airplane Mode. |
| 2 | Link | Reported [Q1] |
| 256 | Not usable | Reported [Q1] |
| 2 to the power of 33 | Meaning unknown. It was on every element except the app itself. | Observed [D3] |

One element can have several bits. The Airplane Mode row was a button, text and a switch. To show just one, check for a switch and a search field before button and text.

**On or off** is read from value 53 of elements with the switch bit.

| Value | Result to return | How certain |
| --- | --- | --- |
| String `0` | Off | Observed [D3] |
| String `1` | On | Assumed. No switch that is on was read. |
| Another value or none | `unknown` | |

A **search field** had an empty name and a hint in its value. [D3] In Settings the value was `검색` (Search). Do not take this value for text the user entered. We do not know how the value changes after input.

We found no bit that marks an **ordinary input field**. Do not conclude that it is not an input field, but return `unknown`.

The display of Calculator had an empty name and value, and the displayed value `0` came after `value:` in the identifier. We did not read a value other than 0. [D4] Other apps may differ, so do not use this as a general rule.

Only elements that are visible on screen and reachable by VoiceOver are reported to come. [Q1]

### 1.4 Time

Results of reading six times each, about 5 seconds apart, with one tunnel kept open. [D3]

| Part | Calculator | First screen of Settings |
| --- | --- | --- |
| Tunnel and service connection of the first round | 1.5 s | 1.7 s |
| Opening the service again from the second round | 0.10 to 0.19 s | 0.11 to 0.75 s |
| From the request to the first data | 1.31 to 1.35 s | 1.10 to 1.92 s |
| From the request to the data with identifiers | 1.84 to 2.14 s | 1.39 to 2.89 s |

The first reading right after a restart took 2.0 seconds to the first data and 3.4 seconds to the identifiers. Decoding took at most 14 milliseconds.

For a reading with identifiers, allow 3 seconds from the request or 2 seconds from the first screen data, whichever ends later. Cap both at 8 seconds from the request. A further screen without identifiers does not move this deadline. A quick reading still stops at the first data. The stop exchange has a separate upper limit of two seconds.

The tests waited up to 8 seconds for the first data. We chose this value. It is not part of the protocol.

### 1.5 What to do when finishing

**Closing the connection without sending false is reported to make the iPhone slow.** The device reads the screen again about every 0.9 seconds, and the CPU use of the Home Screen process rose to 90 to 100%. Another program that connects later cannot end this state. [P1]

1. Send false however it ends: success, failure, timeout or interruption.
2. Wait until a reply comes or the device closes the connection. A one-second timeout was reported. [P1]
3. Discard the service connection after each reading. The tunnel can stay in use.
4. If this could not be confirmed, report it and stop the current operation. A later request must use a fresh service connection.

On the iPhone we tried, sending false closed the service connection. Opening only the service again worked. [D3]

The host accepts a complete acknowledgment or return value on channel zero with the stop call's number and a positive conversation index. The host allows two seconds from the start of the stop exchange because another dump can still be in flight. Notifications never reset the deadline. Even after a complete stop reply, a screen notification can arrive late. It carries no identifier for the start that caused it. Each service socket therefore carries at most one reading, including when a caller cancels or a reading times out.

The host returns as soon as the complete stop reply arrives. Silence leaves cleanup unconfirmed. After a hangup the local tunnel check has a 100 ms limit and must succeed. In a simulation with three readings, a late dump arrived 1,100 ms after the second stop and the matching response arrived at 1,400 ms. The third reading used the same tunnel. On an iPhone 13 Pro Max with iOS 27, normal stop acknowledgments (kind 0) took 102 to 122 ms. One read ended after part of a reply at 101 ms, well before the deadline.

After a successful reading and confirmed cleanup, the host can open one fresh connection per tunnel in the background and keep it for up to 30 seconds. This sends no start and collects no screen. Any data or closure before use disqualifies the idle socket. This optimization has only been tested with a pretend iPhone.

The host waits up to five seconds for a connection. After that timeout or cancellation, the connection task
still receives and closes a late socket without sending a start. The next reading waits for the pending
handshake to finish before opening another AX socket, an app listener or an orientation connection. This wait
counts against each service's existing deadline. If the adapter itself times out (eight seconds
with jktcp 0.1.8), it can still accept a late handshake but can no longer give the host a socket to close.
In that case the host rejects queued opens before closing the affected tunnel, including its other services.
Otherwise a second unanswered connection could delay the close. The worker can reconnect
on the next eligible request. A refusal or the five-second timeout alone leaves the tunnel in use.

After sending stop, EOF on a live tunnel ends the service session even if only part of the reply arrived.
The tunnel adapter reports a TCP FIN as `BrokenPipe` on the read after the last bytes. This counts as EOF only
with a successful tunnel check. A reset leaves cleanup unconfirmed whenever the bytes so far could belong to
the stop reply, even before the channel number is complete. The host checks the fragment, payload and argument
headers as bytes arrive. A zero fragment count, invalid sequence, impossible length or refusal fails the check
as soon as the available bytes rule out a valid reply. For example, the first byte of type 4 reveals a refusal
even if a FIN arrives before the other three bytes. The host also checks every received argument tag and
value length against the remaining argument area, including headers split across fragments. It skips the
values and stops checking entries at the boundary with the message body.

If the peer closes the write side while the host acknowledges a notification, a complete stop reply may still
follow on the read side. The host keeps the original deadline. A failed notification write alone cannot confirm cleanup.

Without a complete stop reply the host requests socket shutdown, waits at most 100 ms for that shutdown and drops the socket and inbox before releasing the reading lock. Local shutdown alone cannot confirm the stop. The host checks the tunnel separately. An unconfirmed reading cannot authorize input, trigger a retry or open a standby socket. The next authorized request opens a fresh service socket even on the same tunnel. A failed tunnel check also lets the worker request a new tunnel. A failed warm reading can try once on a fresh connection after a confirmed stop or a service close on a live tunnel. No input is repeated. Cancellation still runs the stop exchange.

### 1.6 Errors and limits

| Situation | What it looks like | How certain |
| --- | --- | --- |
| Developer Mode is off | The service is gone from the RSD list, even with the image mounted. | Observed [D2] |
| Only one block of data came | There are elements but no identifiers. Elements whose value is in the identifier, like the display of Calculator, cannot be read. It happened once at 14:41 and once at 15:00. | Observed [D4]. Cause unknown |
| The app in front is busy | The reading stalls, and the first request of a new connection is blocked too | Reported [R1] |
| Reading a tab reached through the `More` list | **The app may quit.** Seen in a UIKit app on iOS 27.0.1 and 27.2.1. Settings, Safari and the Home Screen were fine. | Reported [Q2] |
| Large web page | One element may take 2 to 3.5 seconds | Reported [P2] |
| A second RSD connection in one tunnel | The handshake works but the service connection is refused. Within the first RSD connection, reading several times works. Seen on iOS 27.2.1. | Reported [Q1] |
| The accessibility state of the device is confused | Only the app element comes and its contents are empty. Seen once on iOS 27.0.1. | Reported [Q1] |

**Use the data only after checking that all of it arrived.** If identifiers are needed and only the first data came, clean up the connection and read again. Do not send actions such as presses again. Both times that only one block came, the system log of the device was being received as well. We do not know whether it also happens without the log.

`processDataFromHost:` is said to allow asking for single elements or attributes. The posts do not give the byte format of the request, so it is not described here. [Q1]

### 1.7 Official ways to read without Developer Mode

We found no documented method for this workflow without Developer Mode.

| Candidate | Result | How certain |
| --- | --- | --- |
| This service | Gone from the list when Developer Mode is off | Observed [D2] |
| The service that reads one element at a time | Stays in the list but closes during the DTX greeting | Observed [D2] |
| Reading the iPhone Mirroring window with the accessibility features of the Mac | On macOS 27.2 the area of the iPhone screen was empty | Reported [T1] |
| Reading with Xcode's UI testing | Running an app on an iPhone from Xcode needs Developer Mode. We take it that test apps are the same | First part documented [A5], second part assumed |

## 2. Sources and certainty

[D1] through [D4] identify our device observations in section 9. Other labels record the provenance
of earlier research. Apply the [clean-room rules](../clean-room.md) before using this material.
External reports and recordings do not establish current device behavior.

| Mark | Origin | Scope |
| --- | --- | --- |
| G1–G6, G10 | Historical source review, MIT, revision `abba4dfc` | Accessibility, audit, service discovery, framing and examples |
| G7–G9 | Historical change descriptions | Unconfirmed behavior |
| C1–C4 | External recordings from the historical review | Inspector exchange, incomplete reply and archived values |
| I1–I3 | Licensed device library, MIT, revision `49e95846` | Framing, service discovery and connection setup |
| Q1–Q2, P1–P2, R1, S1, H1, M1, T1 | Historical public descriptions | Unconfirmed reports about whole-screen reading |
| A1 | Apple | <https://developer.apple.com/documentation/accessibility/performing-accessibility-audits-for-your-app> |
| A2 | Apple | <https://developer.apple.com/documentation/accessibility/inspecting-the-accessibility-of-screens> |
| A3 | Apple | <https://developer.apple.com/documentation/uikit/uiaccessibilitytraits> |
| A4 | Apple | <https://developer.apple.com/documentation/uikit/uiaccessibilitytraits/togglebutton> |
| A5 | Apple | <https://developer.apple.com/documentation/xcode/enabling-developer-mode-on-a-device> |

The levels of certainty are:

- **Observed**: marked `[D]` when we confirmed it directly on our iPhone, and `[C]` when we decoded recordings of what Accessibility Inspector and a device exchanged. C1 is a recording from August 2020 with accessibility API version 20. It is old, so it may not hold today.
- **Reported**: in the code or description of a library, or in a public post. We did not reproduce it.
- **Documented**: in Apple's official documentation.
- **Assumed**: inferred from names or values. Do not build on it.
- **Unknown**: no evidence.

**Without a separate mark, nothing here is confirmed on iOS 27.** Only two historical library reports refer directly to iOS 27. The iOS versions in section 1 are given there.

1. When selection mode is on, touches do not reach the app (section 5.2). [G1] [G7]
2. From iOS 27.2, doing the RSD handshake several times behaves differently (section 3.2). [G4] [I2]

idevice has no code for this accessibility service. It was used only to compare the message framing and the connection steps.

## 3. Connecting to the service that reads one element at a time

Use the service of section 1 to read the screen. Of this section, only the note on the RSD handshake in 3.2 applies there too.

The service is named `com.apple.accessibility.axAuditDaemon.remoteserver`. (Reported) [G1]

### 3.1 Through lockdown

Historical reports describe this connection on iOS 17 and later and an audit on iOS 18.4.1. (Reported) [G3] [G6] [G9]

1. Open a lockdown session with a paired device.
2. Send lockdown a plist request with `Request` set to `StartService` and `Service` to the service name above. `Label` holds the client name.
3. Read `Port` and `EnableServiceSSL` from the reply. On failure, `Error` holds a string with the reason.
4. Open a new connection to that port.
5. If `EnableServiceSSL` is true, do a TLS handshake with the pairing certificate. This service **uses TLS only for the handshake and then exchanges data unencrypted on the same connection.** (Reported) [G3]
6. Start the DTX messages of section 4 right away.

Whether it also returns to plain text after the handshake on iOS 27 is not confirmed.

### 3.2 Through RSD

An example list of services from a device with iOS 17.0.3 has `com.apple.accessibility.axAuditDaemon.remoteserver.shim.remote`. The entitlement it asks for is `com.apple.mobile.lockdown.remote.trusted`. The port is not fixed, so read it from the list every time. (Reported) [G4]

The general steps for a service whose name ends in `.shim.remote` are these. (Reported) [G3] [G4] [I3]

1. Open a trusted tunnel and find the port in the RSD service list.
2. Connect to that port over TCP.
3. Send a plist with `Request` set to `RSDCheckin`, `ProtocolVersion` to the string `2` and `Label` to the client name.
4. Receive two plists in order. `Request` is `RSDCheckin` in the first and `StartService` in the second. Do not answer the second.
5. Then start the service's own communication.

On a real iPhone it spoke DTX right after the check-in, without TLS. [D1]

The two libraries describe the RSD change in iOS 27.2 differently.

| Source | Problem seen | Response |
| --- | --- | --- |
| [G4] | Every additional handshake from the host moves the services to new ports, and when that RSD connection closes, the ports close too. | Send the host handshake only once per tunnel. After that, only receive the list. |
| [I2] | A handshake with a UUID other than that of the earlier connection closes all advertised services. | All connections of one tunnel use the same UUID. |

Which description is right is not confirmed. Sending the host handshake only once and also keeping the UUID fixed satisfies both.

### 3.3 Developer image and Developer Mode

- A historical diagnostic adds a line asking whether the developer image is mounted to the message for a failed `StartService`. It is added for every service, so it does not prove that this service needs the image. [G3]
- Historical accessibility tests try to mount the image at the start, both before and after iOS 17. They do not show whether it works without the image. [G6]
- The list of services in 3.2 alone does not tell whether this service is part of iOS or provided by the image. [G4]

On a real iPhone we connected and queried names without the image. [D4] Whether moving through elements needs the image is **unknown**. Pressing did not work even with the image mounted. [D4] Developer Mode is a setting separate from the image, and we **assume** that it is needed. [D2]

## 4. DTX messages

Both accessibility services call remote methods with DTX messages. They ask for no separate channel and use only **channel 0**, which is there from the start. (Observed, reported) [C1] [G1]

### 4.1 Byte layout

A message consists of the message header, the payload header, the argument area and the payload, in this order. Without arguments, the argument area is left out. All integers below are little-endian. (Observed, reported) [C1] [G5] [I1]

**Message header, 32 bytes**

| Offset | Size | Meaning |
| --- | --- | --- |
| 0 | 4 | Start mark. In the order of the bytes sent, `79 5B 3D 1F` |
| 4 | 4 | Length of the header. 32 |
| 8 | 2 | Fragment number, starting at 0 |
| 10 | 2 | Total number of fragments. 1 if not split |
| 12 | 4 | Length of what follows this header |
| 16 | 4 | Message number |
| 20 | 4 | Conversation index. 0 for a request, 1 for its reply |
| 24 | 4 | Channel number. 0 for this service |
| 28 | 4 | 1 if a reply is needed, otherwise 0 |

**Payload header, 16 bytes**

| Offset | Size | Meaning |
| --- | --- | --- |
| 0 | 4 | Message type. See section 4.2 |
| 4 | 4 | Length of the argument area, including the 16-byte argument header. 0 if there is none |
| 8 | 4 | Length of the argument area plus the payload |
| 12 | 4 | Flags. All 0 in C1 |

idevice reads the first 4 bytes of the payload header as 1 byte of type and 3 more bytes. When the type is 255 or less and the rest is 0, both readings give the same result. [I1]

**Argument header, 16 bytes**

| Offset | Size | Meaning |
| --- | --- | --- |
| 0 | 4 | A value whose lowest byte is `F0`. C1 has 496, 1008, 2032 and others. Both libraries send 496. |
| 4 | 4 | All 0 in C1 |
| 8 | 8 | Total length of the argument entries that follow |

Do not check the first value against a fixed 496 when receiving. An earlier description reads the length at offset 8 as a 4-byte length and 4 bytes filled with 0. For the sizes observed, the result is the same.

**Argument entries** alternate between key and value. The key is always the empty value, and the order of the values is the order of the method's arguments. Each entry starts with a 4-byte type number.

| Type number | Value that follows |
| --- | --- |
| `0x0A` | None. Used in the place of the key. |
| `0x01` | 4-byte length and a string |
| `0x02` | 4-byte length and a byte string |
| `0x03` | 4-byte integer |
| `0x06` | 8-byte integer |
| `0x09` | 8-byte floating point number. Only in idevice. [I1] |

Each argument of the accessibility service is made into an `NSKeyedArchiver` binary plist and put into a `0x02` entry. Integers and booleans are put in the same way. The method name is also an archived string object, in the payload. (Observed) [C1]

### 4.2 Message types and replies

| Type | Meaning | How certain |
| --- | --- | --- |
| `0x0` | Acknowledgment without a payload. Also comes when an attribute has no value. | Observed [C1] |
| `0x2` | Method call. Notifications from the device use this form too. | Observed [C1] |
| `0x3` | Reply with a return value in the payload | Observed [C1] |
| `0x4` | Error reply. The payload may hold an error object. | Reported [G5] |
| `0x0707` | Message compressed with LZ4 | Reported. Not in the accessibility recordings. [G5] |

- **A reply is a message with the same message number and a conversation index of 1 or more.** If the conversation index is 0, it is a new call from the device even if the number is the same. Both sides count on their own, so numbers really do collide. In C1, the reply to the host's request 16 and a notification 16 sent by the device both appear. (Observed) [C1]
- Notifications can come between replies, so do not match by order of arrival. (Observed) [C1]
- If "reply needed" is 1 in a message from the device, answer with type `0x0`. Keep the message number and channel and raise only the conversation index by 1. (Reported) [G5] None of the accessibility notifications in C1 needed a reply.
- The first fragment of a split message is only the 32-byte header, and its length field gives the length after joining. Each later fragment has its own header and part of the data. Join them up to the last fragment, then read them as in section 4.1. (Reported) [G5] C1 has no split messages.

### 4.3 Wrapping of values

**Whether a value is wrapped differs by message.** In the tables of sections 5 and 6, a value marked `as is` is not wrapped but only made into an archived object. A value marked `wrapped` is put into a dictionary with the two keys `ObjectType` and `Value`. (Observed) [C1]

- If `ObjectType` is `passthrough`, `Value` is the actual value.
- If `ObjectType` starts with `AXAudit` and ends with `_v1`, it is a named object. `Value` is then again a `passthrough` wrapping, and the dictionary in it holds the fields.
- Field values are each wrapped too, and so are entries in lists.

So sending one named object takes three layers.

```text
wrapping of the named object
└─ passthrough wrapping
   └─ dictionary of fields
      └─ for each field, a passthrough wrapping or another named object
```

Tables that list the fields of an object leave out the wrapping of each field. It is safer to keep an unknown `ObjectType` or field than to treat it as an error.

## 5. Reading one element at a time

### 5.1 Start and checking capabilities

Steps 2 to 5 are sent with "reply needed". (Observed) [C1]

| Step | Method | Argument | Return value | Meaning |
| --- | --- | --- | --- | --- |
| 1 | `_notifyOfPublishedCapabilities:` | dictionary, as is | Do not wait | Each side announces its capabilities. |
| 2 | `deviceCapabilities` | none | list of strings, as is | Names of the methods the device supports |
| 3 | `deviceApiVersion` | none | integer, as is | Accessibility API version. 20 in C1 |
| 4 | `deviceInspectorCanNavWhileMonitoringEvents` | none | boolean, as is | Whether it can move through elements while monitoring events. False in C1 |
| 5 | `deviceInspectorSupportedEventTypes` | none | integer, as is | Supported kinds of monitoring. 2 in C1 |

The keys of the dictionary in step 1 are capability names and the values are integers. Both sides announced `com.apple.private.DTXConnection` as 1 and `com.apple.private.DTXBlockCompression` as 2. The device also announced `com.apple.accessibility.axAuditDaemon.protocolVersion` as 157. This is not the same value as the API version in step 3.

One report associates API version 21 with iOS 15. The version of iOS 27 is not confirmed. (Reported) [G2]

First check that the methods you want to read with are in the reply to step 2. The list in C1 had all methods this document covers for moving, querying attributes and controlling the display.

### 5.2 Messages that change the state of the screen

None of the messages below asks for a reply. (Observed) [C1]

| Method | Argument | Meaning |
| --- | --- | --- |
| `deviceSetAuditTargetPid:` | integer, as is | The process to inspect. Inspector sent 0 after choosing the device. That 0 means the app in front is an assumption. |
| `deviceInspectorShowIgnoredElements:` | boolean, as is | Whether to show elements excluded from accessibility. Inspector sent false. |
| `deviceInspectorSetMonitoredEventType:` | integer, as is | 0 is monitoring off, 2 is the selection mode in which a finger picks an element |
| `deviceInspectorShowVisuals:` | boolean, as is | Turns the highlight on the device's screen on or off. Even after sending false, the border was visible while moving. [D1] |
| `deviceInspectorFocusOnElement:` | `NSNull` as is, element wrapped | `NSNull` clears the focus. A wrapped element moves the focus to that element. [D4] |
| `deviceInspectorPreviewOnElement:` | `NSNull` as is, element wrapped | Assumed to highlight an element in advance or to remove that |
| `deviceHighlightIssue:` | empty dictionary, as is | Assumed to remove the highlight of an audit issue |
| `deviceSetAppMonitoringEnabled:` | boolean, as is | Turns notifications about the app state and accessibility changes on or off |

Two things have to be observed.

- **On iOS 27, while selection mode is on, touches move the inspection focus and do not reach the app.** Set the kind of monitoring to 0 before sending touches. (Reported) [G1] [G7]
- If app monitoring is left on, notifications keep coming while the device is connected. There is no evidence that reading needs it. If you turned it on, send false when finishing. (Reported) [G8]

### 5.3 Moving one element at a time

Send `deviceInspectorMoveWithOptions:` without a reply, and get the result as a `hostInspectorCurrentElementChanged:` notification. (Reported) [G1] The method name is in the capability list of C1, but no actual call was recorded. It worked on a real iPhone with the arguments below. [D1]

The argument is one dictionary wrapped as `passthrough`. Each field of the dictionary is wrapped as `passthrough` too.

| Field | Format | Reported value | Meaning |
| --- | --- | --- | --- |
| `direction` | 32-bit integer | See the table below | Direction to move |
| `allowNonAX` | boolean | false | Assumed: whether to allow what is not an accessibility element |
| `includeContainers` | boolean | true | Assumed: whether to include container elements |

| `direction` | Move |
| --- | --- |
| 3 | Previous |
| 4 | Next |
| 5 | First |
| 6 | Last |

We do not know the meaning of other values.

Apple's documentation explains that Inspector moves in the order used by features such as VoiceOver. Auto-play moves repeatedly from the current element to the end of the screen. (Documented) [A2] In Calculator on a real iPhone, an element that had already been read came after the last one. [D1] We do not know whether other screens do the same, so treat both no answer and a repeated element as the end. We also do not know whether elements scrolled off screen come up, or whether the app scrolls as the focus moves.

The evidence on using monitoring and moving together disagrees. The device in C1 answered that it is not possible, but a historical example turns on monitoring 2 and then sends `Next`. (Reported) [G10] On a real iPhone, moving worked with monitoring 0. [D1]

The argument of the **`hostInspectorCurrentElementChanged:` notification** is one wrapped `AXAuditInspectorFocus_v1`. (Observed) [C1]

| Field | Meaning |
| --- | --- |
| `ElementValue_v1` | The current element, an `AXAuditElement_v1`. **If the focus is empty, the field itself is missing.** |
| `SpokenDescriptionValue_v1` | The spoken sentence. An empty string if the focus is empty |
| `CaptionTextValue_v1` | The sentence for captions. In C1 it was the same as the spoken sentence. |
| `InspectorSectionsValue_v1` | List of `AXAuditInspectorSection_v1` with the attributes that can be queried, by section |

The fields of `AXAuditElement_v1` are:

| Field | Meaning |
| --- | --- |
| `PlatformElementValue_v1` | Byte string that points at the element. 20 bytes in C1. Do not interpret it or assume a fixed length. |
| `AccessibilityIdentifier_v1` | Identifier set by the app. Not guaranteed to be unique. |

We do not know whether `PlatformElementValue_v1` can be used after the connection has dropped. The reported use was within one session. (Reported) [G2]

`AXAuditInspectorSection_v1` holds `IdentifierValue_v1`, `TitleValue_v1` and `ElementAttributesValue_v1`. The last field is the list of attribute descriptions of section 5.4. The sections in C1 were:

| Section identifier | Attributes in it |
| --- | --- |
| `iOS_Basic_v1` | `Label`, `Value`, `TraitsHumanReadable`, `Identifier` |
| `iOS_Actions_v1` | Actions the element supports. Not needed for reading. |
| `iOS_Element_v1` | `ElementClassName`, `ElementMemoryAddress`, `ElementViewControllerClassName` |
| `iOS_Hierarchy_v1` | `_AXHierarchyElementsAttribute` |

The spoken sentence joined text, value and traits into one sentence. Do not take it apart but query each field separately.

### 5.4 Reading attributes

Send `deviceElement:valueForAttribute:` with "reply needed". The first argument is the `AXAuditElement_v1` from the notification, the second an `AXAuditElementAttribute_v1`. Both arguments and the return value are wrapped. (Observed) [C1]

| Field of `AXAuditElementAttribute_v1` | Format | Meaning |
| --- | --- | --- |
| `AttributeNameValue_v1` | string | Name of the attribute to query |
| `HumanReadableNameValue_v1` | string | Name to show on screen |
| `ValueTypeValue_v1` | integer | Kind of value. In C1, 2 for ordinary attributes, 1 for actions, 256 for development attributes |
| `PerformsActionValue_v1` | boolean | Whether it is an action |
| `SettableValue_v1` | boolean | Whether it can be changed |
| `DisplayAsTree_v1` | boolean | Whether to show it as a tree. True only for the hierarchy attribute. |
| `DisplayInlineValue_v1` | boolean | Whether to show it on one line. True only for traits. |

Inspector sent back the full attribute description from the notification. A second account describes sending only `AttributeNameValue_v1` and querying `Label` and `Identifier`. [C1] [G1] On iOS 27, first try sending back the description from the notification as it is.

The replies in C1 were as follows. The recording ends midway, so the answers to many requests are not confirmed. **Do not read a missing reply as `no value`.**

| Attribute | Format of the reply |
| --- | --- |
| `Label` | string |
| `Value` | string |
| `TraitsHumanReadable` | list of strings. Each entry is wrapped too. |
| `Identifier` | string |
| `ElementClassName`, `ElementMemoryAddress`, `ElementViewControllerClassName` | `0x0` reply without a payload |
| `_AXHierarchyElementsAttribute` | `AXAuditNode_v1`. Child nodes are a list in `ChildrenValue_v1`. [D1] |
| `Traits` | integer. Not in C1 but confirmed on a real iPhone. [D1] |

Another recording has a reply with `NSNull` inside `passthrough`. Accept both `0x0` and `NSNull` as replies without a value. (Observed) [C1] [C4] However, we cannot tell which request C4 answers.

Only one element was queried in this recording. Whether switches and input fields come in the same format is not confirmed.

### 5.5 Whether everything can be read at once

C2 has a reply with one `AXAuditNode_v1`. (Observed) [C2]

| Field | Meaning |
| --- | --- |
| `AuditElementValue_v1` | The element, an `AXAuditElement_v1` |
| `HumanReadableDescriptionValue_v1` | Description of the element |
| `HumanReadableRoleDescriptionValue_v1` | Description of the trait or role. Assumed to follow the language of the device |
| `IsIgnoredValue_v1` | Whether it is excluded from accessibility |

Asking for `_AXHierarchyElementsAttribute` on a real iPhone returned the same format. Child elements were in `ChildrenValue_v1`, and there was no position field. [D1] **This is not confirmed as a way to read the whole screen at once.**

The capability list of C1 also has methods whose meaning and arguments we do not know. Do not call them going by the name alone.

- `deviceElement:valueForParameterizedAttribute:withObject:`
- `deviceFetchSpecialElement:`
- `deviceInspectorEnable:`
- `deviceInspectorLockOnCurrentElement`
- `deviceInspectorInformCurrentCursorPosition:`
- `deviceCurrentState`
- `deviceRunningApplications`
- `devicePerformFinalCleanup`

### 5.6 Position

- A report says that on an iPhone 13 with iOS 18.4.1, querying the attribute names `AXFrame`, `AXBounds`, `AXPosition` and `AXSize` returned no value. (Reported) [G2]
- `deviceFetchElementAtNormalizedDeviceCoordinate:`, which finds an element by coordinates, returned an empty reply on a real device. From `deviceFetchResolvesElementsOnSimulator`, which the service announces, one report inferred simulator-only support. (Reported) [G2]
- These four attributes and `Frame` gave no value on our iPhone either. [D1] We did not test the method that finds by coordinates.

### 5.7 Positions in audit results

An audit checks one screen for accessibility problems. (Documented) [A1] Its result includes the rectangle of the element.

| Step | API version 21 or later | API version 20 or earlier |
| --- | --- | --- |
| Get the audit types. Returns a list | `deviceAllSupportedAuditTypes` | `deviceAllAuditCaseIDs` |
| Start the audit. The argument is the list of types | `deviceBeginAuditTypes:` | `deviceBeginAuditCaseIDs:` |
| Completion notification | `hostDeviceDidCompleteAuditCategoriesWithAuditIssues:` | Same |

(Reported) [G2] Reports disagree on whether audit types are integers or strings from version 21. [G1] [G2] The format of the entries is not confirmed. Send the received list back as it is without interpreting it. In the recording of version 20, neither the list of audit types nor the start argument was wrapped. (Observed) [C1] For 21 and later this is not confirmed.

The completion notification brings a list of `AXAuditIssue_v1`. In C3 the list is wrapped as `passthrough` and each entry is wrapped too. The fields that matter for reading positions are these. (Observed, reported) [C1] [C3] [G2]

| Field | Meaning |
| --- | --- |
| `AuditElementValue_v1` | The `AXAuditElement_v1` with the problem |
| `ElementRectValue_v1` | Rectangle. An `NSValue` object in which `NS.special` is 3 and `NS.rectval` is a string of the form `{{x, y}, {width, height}}` |
| `IssueClassificationValue_v1` | Integer for the kind of problem |
| `auditTestTypeValue_v1` | Name of the kind of problem. Reported to come on iOS 15 and later. |

We assume that the rectangle is in points. We do not know the reference point in landscape.

An audit cannot stand in for the positions of all elements. Elements without problems do not appear, and "no element" cannot be told from "no problem". We also do not know whether the screen changes during an audit.

## 6. Notifications sent by the device

Notifications come at any time, regardless of requests. If the reader stops to wait for one of them, other replies are blocked too, so keep receiving and handling unknown notifications as well. (Reported) [G7]

| Method | Argument | Meaning |
| --- | --- | --- |
| `hostInspectorCurrentElementChanged:` | `AXAuditInspectorFocus_v1`, wrapped | The current element changed. Also comes when the focus is cleared. |
| `hostInspectorMonitoredEventTypeChanged:` | integer, as is | The kind of monitoring changed. On iOS 27 it is reported to come also when an automation tool touches the screen. [G7] |
| `hostInspectorNotificationReceived:` | string, wrapped | The app's notification of an accessibility change. C1 has `UIAccessibilityLayoutChangedNotification`. |
| `hostAppStateChanged:` | dictionary, as is | The state of an app changed. Holds `state`, `state_description`, `displayID`, `execName`, `pid` and others. |

All four were observed in C1. The notification about the current element has no number that says which move it results from. Send only one move at a time, and send the next after a result or a timeout, to make matching easier. We do not know how to tell them from notifications caused by the user touching the screen or the app changing.

## 7. Errors and unusual situations

The allowed recordings contain no error payload actually sent by the accessibility service. Do not assume error codes or texts.

| Situation | What it looks like | How certain |
| --- | --- | --- |
| The service did not start | `Error` string in the lockdown reply | Reported [G3] |
| Developer Mode is off | The service is in the RSD list and `RSDCheckin` works, but the connection closes during the DTX greeting | Observed [D2]. Cause assumed |
| The service is not in the RSD list | The port cannot be found. This alone does not tell whether it is because of the image. | Reported [G3] |
| Error in a method call | DTX type `0x4` | Reported [G5] |
| An attribute has no value | DTX type `0x0` without a payload | Observed [C1] |
| No focus | No `ElementValue_v1` in the notification about the current element | Observed [C1] |
| No reply or notification comes | Timeout. The end of the elements, a locked screen and a lost connection cannot be told apart. | Unknown |
| The DTX start mark is different | Message boundaries were lost. Also suspect a mismatch in how TLS is handled. | First part reported [G5], second part assumed |
| The screen changed and an element is gone | What a query for an old element returns | Unknown |
| The device is locked | How starting the service and reading behave | Unknown |

We found no time limit for replies in the protocol. A reported 5-second timeout is specific to that implementation. [G5]

## 8. Limits of the service that reads one element at a time

The `remoteserver` of sections 3 and 5 to 7 is not used to read the screen. It gives no positions, takes 24.4 seconds for one screen of Calculator, and shows a green border. This is what can be learned from that service alone.

| Needed | Verdict | Evidence and limits |
| --- | --- | --- |
| Text | Possible | Comes as the `Label` attribute and the spoken sentence. [D1] [C1] [G1] |
| Value | Possible (not confirmed on iOS 27) | Comes as the `Value` attribute. [C1] |
| Kind | Possible | `TraitsHumanReadable` gives a list of trait names for people. In the recording they came in a language other than English, so do not compare them with fixed strings. The `Traits` attribute sometimes gives an integer. We assume that it can be used to judge independently of the language, but did not confirm the meaning of each bit. [D1] [C1] |
| Position | No general way | On a real iPhone, all five candidate attributes gave no value. [D1] Four of them were reported to be the same on iOS 18.4.1. Audit results have rectangles, but only for elements with problems. [G2] |
| On or off | Unknown | There is no record of reading a switch. Apple's public traits include `selected`, `notEnabled` and, from iOS 17, `toggleButton`, but we do not know whether they appear in replies of this service. [A3] [A4] |
| Whether it is an input field | Unknown | There is no record of reading an input field. The list of traits published by Apple has none for an ordinary input field either, only for a search field. [A3] |

### Answers by question

| Question | Answer |
| --- | --- |
| Is moving one element at a time the only way to read? | With this service, yes. There is another service that sends the whole screen (section 1). The hierarchy attribute gave the queried element and its children. We do not know whether an element gives the whole screen. [D1] There are also methods whose meaning we do not know (section 5.5). |
| Can positions and kinds be received at once? | We found no way with this service. The service of section 1 sends them together. [D3] An audit gives the positions of several elements at once, but only of elements with problems, and without their kinds. |
| Does the iPhone show a sign while it is read? | With the display turned on, yes. Apple's documentation explains that the selected element is highlighted in green in an iOS app. [A2] **The green border was visible even when the message to turn the display off was sent before moving.** [D1] We do not know how to hide it. |
| Is Developer Mode needed? | We assume so. With it off, the connection closed during the DTX greeting even with the image mounted. [D2] |
| Is the developer image needed? | Not for connecting and querying names. [D4] Whether moving needs it is not known. The service of section 1 worked without the image. [D3] The tests in the allowed material either ran with the image mounted first or do not say whether there was one. |

## 9. Record of the tests on a real iPhone

Tested on one iPhone of the owner. The text marks the tests like this.

| Mark | Service | Developer Mode | Developer image |
| --- | --- | --- | --- |
| `[D1]` | Reading one element at a time | On | We were told it was mounted |
| `[D2]` | Reading one element at a time | Off | 1 |
| `[D3]` | Reading the whole screen | On | 0 |
| `[D4]` | Reading the whole screen, and pressing with the service that moves one element at a time | On | 0. Mounted only for the last press test |

### 9.1 Reading the whole screen [D3]

Tested without a cable after turning Developer Mode on and restarting. No press and no move was sent.

| Item | Calculator | First screen of Settings |
| --- | --- | --- |
| Elements | 24. The same in all 9 readings | 15. The same in all 6 readings |
| Position | All 24 on screen, with the buttons evenly in 4 columns | All 15 on screen |
| Kind | Digits and operators are keyboard keys, the two at the top are buttons | Heading, buttons, switch, search field |
| Switch | None | Airplane Mode with the value `0`. The same all six times |
| Cleanup | All 9 times confirmed by an answer from the device or the connection closing | Confirmed all 6 times |

About the green border: the owner looked at the screen in the middle of six readings of Calculator and said there was none. The Calculator readings after that were not confirmed by the owner. While Settings was read, the owner was not looking at the screen, so it is **not checked**.

### 9.2 Pressing elements [D4]

**Only reading worked. Pressing did not work with or without the image.** We first tested without the image. In the same state as [D3], we pressed the `일반` (General) row in Settings twice and the `5` in Calculator three times. We varied the app and the method, but each time the device sent only an acknowledgment.

This is how the `일반` row on the first screen of Settings was tested.

| Item | Press without moving the focus | Press after moving the focus |
| --- | --- | --- |
| Checking the target | Asking for the name with `ElementData` of attribute 60 returned the same `일반`. | Giving the element to `deviceInspectorFocusOnElement:` moved the focus to it. |
| Supported actions | Not queried | The device announced `AXAction-2010`, `AXAction-2007` and `AXAction-2006`. |
| Request sent | `AXAction-2010`, without an element identifier | The element the device gave and the description of `AXAction-2010`, sent back as they were |
| Reply | Acknowledgment without a payload after 235 milliseconds | Acknowledgment without a payload after 234 milliseconds |
| Screen | Did not change. The owner confirmed it too | Did not change in two more readings. The owner confirmed it too |
| Green border | **Not checked** | Flashed once. The owner saw it |

In Calculator, the focus was not cleared until the result had been read.

| Method | Basis | Reply | Display |
| --- | --- | --- | --- |
| Turn off the display and monitoring, set the focus directly, then send back the action the device gave | Request format [C1] | 233 milliseconds, acknowledgment without a payload | Still `0` |
| Turn on app monitoring, selection mode and the display, then send the same request | The state when Inspector presses [C1] | 230 milliseconds, acknowledgment without a payload | Still `0` |
| Move one element at a time to set the focus, and send with an empty dictionary in the place of the value | Reported request format [G1] | 233 milliseconds, acknowledgment without a payload | Still `0` |

The display was checked by reading the whole screen about 1 second and 4 seconds after each press. The value was at the end of the identifier of the display element. The owner also confirmed that no digit was pressed. Whether the border remained after the test and whether finger touches worked was **not checked**. The device answered the requests to turn off the display and selection mode that had been turned on.

**An acknowledgment without a payload does not mean that it was pressed.** Read the screen again after pressing to check.

#### Finger presses compared with the device log

Without the image, we pressed the `5` in Calculator several times with a finger in one run, and once by pressing the element in another, and compared the device logs.

| Log | Finger | Pressing the element |
| --- | --- | --- |
| `backboardd`, which handles touch input | Handled the touch and lift and sent them to Calculator | No touch entry |
| `Calculator` | Received screen events and logged that a button was pressed | No entry for 5 seconds after the press |
| Accessibility service | No entry about a press | No entry about handling or refusing the press |
| Display | `5` went in 9 times | **Could not be read** |

**There was no trace of the element press reaching Calculator.** However, the log has gaps. The finger entered `5` 9 times, but only 5 entries of a pressed button came. So a missing entry alone does not prove that it did not arrive. The log was also limited to the processes of Calculator, accessibility, `backboardd` and `SpringBoard`.

When the focus was moved, the accessibility service logged `allowDeveloperAttributes: NO` once. This was not an entry about the press request, and we do not know whether it has to do with the press not working.

#### One more press with the image mounted

After mounting the image, we sent the same element press to the `5` in Calculator once. The RSD list had 64 services without the image and 85 this time.

- The display was still `0`, and the owner also confirmed that no `5` appeared. The green border was visible. The reply was an acknowledgment without a payload after 455 milliseconds.
- For 5 seconds after the press there was no Calculator entry and no touch entry, and no refusal or error either.
- `allowDeveloperAttributes` was `NO` even with the image mounted.
- Reading the whole screen also worked with the image mounted. In one of five readings, the data with identifiers did not come (section 1.6).
- The first attempt, started at 14:59, lacked this data, so the display could not be read. We therefore stopped before sending a press. The results above are from the press sent at 15:02.

This result alone does not establish why pressing failed. See [developer image observations](../without-ddi.md).

### 9.3 Reading one element at a time, Developer Mode on [D1]

Tested once. Developer Mode was on, and we connected without a cable through the RSD of the network tunnel. We were told that the image was mounted and did not query it in the test. The iOS version was not queried either.

| Item | Result |
| --- | --- |
| Connection | The `.shim.remote` service was in the RSD list, and it spoke DTX after `RSDCheckin`. |
| Moving | With the display off and monitoring 0, `First` and `Next` worked. After 23 elements, one that had already been read came again. |
| Text | The names of the digits 0 to 9 and the operators were read as `Label`. |
| Kind | Digits and operators came as `키보드 키` (keyboard key), two other elements as `버튼` (button). The `Traits` attribute gave an integer for two of three elements and a reply without a payload for one. |
| Position | `AXFrame`, `AXBounds`, `AXPosition`, `AXSize` and `Frame` all gave a reply without a payload for three elements. |
| Time | 24.4 seconds, waiting for the move and three attributes one after another. The moves alone took 8.0 seconds. |
| Hierarchy | `_AXHierarchyElementsAttribute` of the first element gave 2 nodes. This was not the whole screen. |
| Green border | **It was visible although we had first sent the request to turn the display off.** The owner saw it on the screen. |

In the test where the border was seen, the order sent was monitoring 0, display false, ignored elements false, target process 0, clearing the focus, moving. No request to turn the display on was ever sent. We assume that the border appears when the focus moves. In [D4], where the focus moved once, it flashed once, and in [D3], where it did not move, it was not seen. We do not know whether it goes away afterwards.

### 9.4 Reading one element at a time, Developer Mode off [D2]

After turning it off and restarting, we tested twice in the same way, with the same result.

| Step | Result |
| --- | --- |
| State of the device | Developer Mode was false. 1 developer image was mounted. |
| Pairing and tunnel | Connected with the pairing made before turning it off. |
| RSD list | The `.shim.remote` accessibility service was still there. |
| Service connection | Worked up to the port connection and `RSDCheckin`. |
| DTX greeting | **The device closed the connection without sending a single byte.** |

Compared with [D1], `com.apple.accessibility.axAuditDaemon.remoteAXService` and `com.apple.instruments.dtservicehub` were gone from the RSD list.

It was blocked even with the image mounted, so a missing image is not the cause. We assume that Developer Mode is needed. After turning it on again, `remoteAXService` was back in the list and could be read without the image. [D3] The service that reads one element at a time also connected without the image after turning it on again. [D4] USB was not tested.

### 9.5 Remaining tests

| To check | Passes when |
| --- | --- |
| Position | Pressing at the received position presses that button |
| Switch that is on | The value comes as `1` |
| Ordinary input field | It can be told from buttons and text |
| Search field with text in it | The hint and the entered text can be told apart |
| Landscape | Positions match the turned screen |
| Signs on screen while reading Settings | There is no green border |
