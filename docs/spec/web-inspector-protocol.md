# Reading Safari's network activity: wire protocol

How a computer finds a Safari page on an iPhone, attaches to it, reads its network activity and lets it go, through `com.apple.webinspector.shim.remote`. Written for issue #59. Checked on 2026-12-24.

**Only the check-in has been seen on our own iPhone.** Everything after it comes from WebKit's public source and from what other people reported, mostly over the older cable service `com.apple.webinspector`. That both services speak the same messages after the check-in is an assumption. Section 7 tests it first.

## Reading guide

| Mark | Meaning |
| --- | --- |
| [observed] | Seen on our iPhone, iOS 27 |
| [webkit] | In WebKit's public source or protocol files |
| [apple] | In Apple's or WebKit's documentation |
| [reported] | Described in a public article, issue, pull request or log by someone else |
| [library] | In the source of `idevice`, the library we use |
| [inferred] | Our conclusion. Not confirmed |
| [proposed] | A choice made here. May be changed |
| [unknown] | No usable source. The phone has to answer |

**The format between the computer and the phone is partly a guess.** WebKit's source shows only its own side on the phone. Names such as `WIRMessageDataKey` are there, but which message carries them was pieced together from those names and from the reports. The reports are not proof: see the [clean-room rules](../clean-room.md).

Letters such as R1 refer to [Sources](#9-sources). All sample values are invented.

## 1. Overview

There are three layers. Each one is carried inside the one above.

1. **Frame:** a length followed by a binary property list.
2. **Relay message:** a dictionary with a selector and an argument. It talks to the inspector service on the phone.
3. **Inspector message:** JSON, as in WebKit's inspector protocol. It talks to one page.

| Step | Computer sends | Phone sends |
| --- | --- | --- |
| 1 | check-in | check-in reply, then a service start message |
| 2 | `_rpc_reportIdentifier:` | `_rpc_reportCurrentState:`, `_rpc_reportConnectedApplicationList:` |
| 3 | `_rpc_forwardGetListing:` for Safari | `_rpc_applicationSentListing:` |
| 4 | `_rpc_forwardSocketSetup:` for one page | `_rpc_applicationSentData:` carrying `Target.targetCreated` |
| 5 | `_rpc_forwardSocketData:` carrying commands | `_rpc_applicationSentData:` carrying replies and events |
| 6 | `_rpc_forwardDidClose:` | nothing is known to come back |

**Needed on the phone:** Settings > Apps > Safari > Advanced > Web Inspector. [apple A1] Private tabs, a locked screen and lockdown mode: [unknown].

## 2. Frames

- **Length:** 4 bytes, unsigned, big-endian. It counts the property list only, not itself. [reported R1, R2]
- **Body:** one binary property list (`bplist00`). [reported R1, R2]
- The check-in uses the same length but an XML property list, as `idevice` sends it [library]. That check-in succeeded on our service. [observed]
- That the frames after the check-in keep this form on our service: [inferred].

**Plain or wrapped.** There are two possible body forms. **Which one our service wants is not settled.**

| Form | Body | Evidence |
| --- | --- | --- |
| Plain | the relay message itself | [inferred] from two reports that do not mention a wrapper: iOS 27.0.1 answered a binary property list with a 4-byte length [reported R2], and a 2024 byte dump of a received message shows `__argument` and `__selector` at the top level [reported R3]. The dump has no length field, so the tool may have unwrapped it first |
| Wrapped | a dictionary with one key, `WIRFinalMessageKey`, whose data value is the relay message as another binary property list | A byte example from the iOS 7 to 9 years [reported R1]. During the iOS 11 beta a device closed the connection after a wrapped message, and a maintainer suspected that iOS 11 does not support "partial" property lists [reported R4]. That may mean splitting only, not the wrapper |

**Sending:** use the plain form first. If the phone does not answer, close, and try the wrapped form on a new connection. [proposed] Our own messages are short, so splitting them is not specified here.

**Reading:** accept these three forms. [proposed]

| Top-level key | Do |
| --- | --- |
| `__selector` | it is a relay message |
| `WIRPartialMessageKey` | keep the data value and wait for the next frame |
| `WIRFinalMessageKey` | add the data value to what was kept, then read the result as a relay message |

That split messages use these two keys and have to be joined is [reported R9], by a client tested on iOS 27.2. Joining the bytes in order of arrival is [inferred]. Whether iOS 27 really splits: [unknown]. Any other top-level dictionary is an error. Report its key names, not its values.

**Reading rules** [proposed]

- A frame may arrive in several reads, and one read may hold several frames.
- A length of 0 or above 128 MiB means that the stream is out of step: close. A 50 MB body in base64 is about 67 MB (section 5.3), and WebKit sends it in one piece unless splitting was agreed (section 4.2).
- Apply the same limit to a joined message.
- Ignore selectors and keys that are not listed here. Count them for the log, by name only.

## 3. Finding the page

Every relay message has two keys.

| Key | Type |
| --- | --- |
| `__selector` | string, ends with a colon |
| `__argument` | dictionary |

### 3.1 First message: say who we are

Generate one random UUID for the connection and use it in every message.

```text
__selector: _rpc_reportIdentifier:
__argument:
  WIRConnectionIdentifierKey: "11111111-2222-4333-8444-555555555555"
```

On iOS 27.0.1, over the cable service, three answers came back in this order: `_rpc_reportCurrentState:` (with `WIRAutomationAvailabilityKey`), `_rpc_reportConnectedApplicationList:`, `_rpc_reportConnectedDriverList:`. [reported R2] An older simulator log has `_rpc_reportSetup:` instead of the state message. [reported R5] Wait for the application list, and do not depend on the order or on the other two. [proposed]

### 3.2 Application list

`_rpc_reportConnectedApplicationList:` has `WIRApplicationDictionaryKey`, a dictionary from application identifier to application. [reported R5, R6]

| Key | Type | Notes |
| --- | --- | --- |
| `WIRApplicationIdentifierKey` | string | `PID:` and a process number on a phone. Changes when the app restarts |
| `WIRApplicationBundleIdentifierKey` | string | `com.apple.mobilesafari` for Safari |
| `WIRApplicationNameKey` | string | may be empty |
| `WIRIsApplicationProxyKey` | boolean | true for a process that works for another app |
| `WIRIsApplicationActiveKey` | integer | 1 in the log. Other values: [unknown] |
| `WIRHostApplicationIdentifierKey` | string | on a proxy: the application it works for |

The list can be asked for again with `_rpc_getConnectedApplications:`, whose argument is only the connection identifier. [reported R1]

Changes arrive without asking. [reported R1, R2, R7]

| Selector | Meaning |
| --- | --- |
| `_rpc_applicationConnected:` | an application appeared |
| `_rpc_applicationUpdated:` | its details changed |
| `_rpc_applicationDisconnected:` | it is gone |

Their arguments are taken to be one application in the form above. [inferred] Safari may be missing from the first list and appear a moment later. [reported R2]

### 3.3 Page list

```text
__selector: _rpc_forwardGetListing:
__argument:
  WIRConnectionIdentifierKey: <ours>
  WIRApplicationIdentifierKey: "PID:100"
```

The answer is `_rpc_applicationSentListing:` with `WIRApplicationIdentifierKey` and `WIRListingKey`. The listing is a dictionary from the page number **as a string** to a page. [reported R5, webkit W1]

| Key | Type | Notes |
| --- | --- | --- |
| `WIRPageIdentifierKey` | **integer** | the number to attach with |
| `WIRTypeKey` | string | `WIRTypeWebPage` for a page. `WIRTypeWeb` before iOS 13 |
| `WIRTitleKey` | string | |
| `WIRURLKey` | string | `about:blank` when nothing has loaded |
| `WIROverrideNameKey` | string | optional |
| `WIRConnectionIdentifierKey` | string | **only while someone is attached**: the identifier of that connection |
| `WIRHasLocalDebuggerKey` | boolean | only when true |
| `WIRHostApplicationIdentifierKey` | string | optional |

- **Listings also arrive unasked,** for example while a page navigates. WebKit gathers changes for 0.2 seconds first. [webkit W1, reported R2, R8]
- **Check the application identifier of every listing.** One for another app can arrive while waiting. [reported R8]
- An app suspended in the background does not answer. Ask active apps only and set a time limit. [reported R9]
- Other types in a listing are not pages: `WIRTypeJavaScript`, `WIRTypeServiceWorker`, `WIRTypeAutomation`, `WIRTypeITML`, `WIRTypeWasmDebugger`. [webkit W2] Skip them.
- A listing does not say which tab is on the screen. A background tab can be attached to and answers. [reported R10] **Let the owner choose by title and address, and never attach to every page to find out.** [proposed]

## 4. One page

### 4.1 Attach

Generate a second random UUID, the sender. It names this session.

```text
__selector: _rpc_forwardSocketSetup:
__argument:
  WIRConnectionIdentifierKey: <ours>
  WIRApplicationIdentifierKey: "PID:100"
  WIRPageIdentifierKey: 1
  WIRSenderKey: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"
```

- These four keys are the ones in public examples. [reported R1, R5]
- The page number must be an integer. WebKit drops the message without a word if it is not a number. [webkit W1] A client that hung on iOS 26.4.2 was repaired by two changes made together: converting this number to an integer, and sending `Target.setPauseOnStart` with false. [reported R7] Which one mattered is not said.
- WebKit also reads two optional keys. [webkit W1] That the service passes them on: [inferred].

| Optional key | Effect | Use |
| --- | --- | --- |
| `WIRAutomaticallyPause` | boolean. Asks for a pause | **never send** |
| `WIRMessageDataTypeChunkSupportedKey` | boolean. Allows split messages (section 4.2) | leave out at first [proposed] |

**There is no error reply.** WebKit ignores the setup if the page number is unknown or if the page already has a remote connection. **It also fails silently when the page does not allow inspection:** WebKit drops the connection and sends only a new listing, without a reason. Such a page is normally missing from the listing, but this can change between listing and attaching. [webkit W1] Success shows as `Target.targetCreated`. On iOS 27.0.1 it came within about 0.2 seconds, and never while Safari's own inspector on a Mac held the page. [reported R2]

If nothing arrives in 10 seconds, detach and tell the owner the possible causes: another inspector holds the page, the page does not allow inspection, the page is not loaded, or the page is gone. [proposed] Whether iOS 26 and later need `Target.setPauseOnStart` with `pauseOnStart: false` before they continue: [unknown]. It asks for no pause, so it is safe to try, but only after an attach without it has failed. Before attaching, a foreign `WIRConnectionIdentifierKey` in the listing already shows that the page is taken.

### 4.2 Data envelope

**The two directions use different keys.** All values that carry JSON are UTF-8 bytes in a property list **data** value, not a string. [webkit W1, reported R1, R3]

| Computer to phone: `_rpc_forwardSocketData:` | Phone to computer: `_rpc_applicationSentData:` |
| --- | --- |
| `WIRConnectionIdentifierKey` | `WIRApplicationIdentifierKey` |
| `WIRApplicationIdentifierKey` | `WIRDestinationKey`: our sender |
| `WIRPageIdentifierKey`: integer | `WIRMessageDataTypeKey`: string |
| `WIRSenderKey` | `WIRMessageDataKey`: the JSON |
| `WIRSocketDataKey`: the JSON | |

Sources: left column [reported R1, R11], right column [reported R3, R11]. Drop a message whose destination is not our sender. It may be left over from an earlier session. [proposed]

| `WIRMessageDataTypeKey` | Meaning [webkit W1, W2] |
| --- | --- |
| `WIRMessageDataTypeFull` | a whole message |
| `WIRMessageDataTypeChunk` | a part, more follow |
| `WIRMessageDataTypeFinalChunk` | the last part |

WebKit splits only if the setup allowed it and the message is 2 MiB or longer. Each part is then at most 2 MiB. Join the bytes first and decode UTF-8 afterwards, since a cut can fall inside a character. If the key is missing, treat the message as whole. [webkit W1; the last rule is proposed]

### 4.3 Commands go to a target inside the page

Since the iOS 13 era a page does not take commands directly. They are wrapped in the `Target` domain. [reported R9, R12] A command sent without the wrapper gets error `-32601`, saying that the domain was not found. [reported R3]

First, the phone announces the target:

```json
{"method":"Target.targetCreated","params":{"targetInfo":{"targetId":"page-7","type":"page"}}}
```

Then commands are sent as JSON **text** inside JSON:

```json
{"id":1,"method":"Target.sendMessageToTarget","params":{"targetId":"page-7","message":"{\"id\":101,\"method\":\"Network.enable\"}"}}
```

Two answers follow. The outer one says only that the text was passed on. **The real answer is the inner one.**

```json
{"result":{},"id":1}
{"method":"Target.dispatchMessageFromTarget","params":{"targetId":"page-7","message":"{\"result\":{},\"id\":101}"}}
```

- Use separate number ranges for outer and inner `id` values. Match inner replies by target and `id`. [proposed]
- An error has `error` with `code` and `message` in place of `result`.
- `targetInfo` may also have `isProvisional` and `isPaused`. Types: `page`, `frame`, `service-worker`, `worker`. [webkit W3] Use `page` only.

**Navigation can replace the target.** Opening another site may start a new page process. [webkit W3, W4]

1. `Target.targetCreated` with `isProvisional: true` announces the new one.
2. `Target.didCommitProvisionalTarget` gives `oldTargetId` and `newTargetId`.
3. `Target.targetDestroyed` ends the old one.

Send the enable commands to the new target as soon as step 1 arrives. Its first requests may still be missed, because only pausing the target would prevent that, and we do not pause. Report the gap instead of hiding it. [inferred] Fetch response bodies from the old target before it goes.

### 4.4 Detach

```text
__selector: _rpc_forwardDidClose:
__argument:
  WIRConnectionIdentifierKey: <ours>
  WIRApplicationIdentifierKey: "PID:100"
  WIRPageIdentifierKey: 1
  WIRSenderKey: <the sender from attach>
```

- The selector is [reported R2, R9, R10]. **The keys are [inferred]:** WebKit's side needs the page number and the matching connection identifier [webkit W1], and the service needs the application to pass it on.
- Send `Console.disable` and `Network.disable` first and wait up to 1 second for their replies. [proposed]
- Write everything out before closing the socket. A client that closed at once could lose the message. [reported R2]
- Detach on every way out: finished, failed, interrupted, time over.
- If the connection just drops, WebKit closes the session itself when the service tells it so. [webkit W1] On iOS 27.0.1 a new session worked right after such a drop. [reported R2] An iOS 27.2 **simulator** kept the page blocked until it navigated. [reported R10]

## 5. Commands we need

All names here are the same in WebKit's protocol files for iOS 27.0 and 27.3. [webkit W3] Commands go inside `Target.sendMessageToTarget`. "?" marks optional fields.

### 5.1 The smallest set

| Command | Parameters | Returns |
| --- | --- | --- |
| `Network.enable` | none | nothing |
| `Network.getResponseBody` | `requestId` | `body`, `base64Encoded` |
| `Network.disable` | none | nothing |
| `Page.getCookies` | none | `cookies` |
| `Console.enable` | none | nothing |
| `Console.disable` | none | nothing |

`Page.getCookies` does not check whether the `Page` domain is enabled [webkit W5], so `Page.enable` is not needed.

### 5.2 Requests

**Only what happens after `Network.enable` is reported.** Open WebSockets are the exception: they are announced again. [webkit W5]

| Event | Fields |
| --- | --- |
| `Network.requestWillBeSent` | `requestId`, `frameId`, `loaderId`, `documentURL`, `request`, `timestamp`, `walltime`, `initiator`, `redirectResponse`?, `type`?, `targetId`? |
| `Network.responseReceived` | `requestId`, `frameId`, `loaderId`, `timestamp`, `type`, `response` |
| `Network.dataReceived` | `requestId`, `timestamp`, `dataLength`, `encodedDataLength` |
| `Network.loadingFinished` | `requestId`, `timestamp`, `sourceMapURL`?, `metrics`? |
| `Network.loadingFailed` | `requestId`, `timestamp`, `errorText`, `canceled`? |
| `Network.requestServedFromMemoryCache` | `requestId`, `frameId`, `loaderId`, `documentURL`, `timestamp`, `initiator`, `resource` |

| Object | Fields |
| --- | --- |
| `request` | `url`, `method`, `headers`, `postData`?, `referrerPolicy`?, `integrity`? |
| `response` | `url`, `status`, `statusText`, `headers`, `mimeType`, `source`, `requestHeaders`?, `timing`?, `security`? |
| `metrics` | all optional: `protocol`, `priority`, `connectionIdentifier`, `remoteAddress`, `requestHeaders`, `requestHeaderBytesSent`, `requestBodyBytesSent`, `responseHeaderBytesReceived`, `responseBodyBytesReceived`, `responseBodyDecodedSize`, `securityConnection`, `isProxyConnection` |
| `timing` | `startTime`, `redirectStart`, `redirectEnd`, `fetchStart`, `domainLookupStart`, `domainLookupEnd`, `connectStart`, `connectEnd`, `secureConnectionStart`, `requestStart`, `responseStart`, `responseEnd` |

- **Time:** `timestamp` and the first four `timing` values are seconds on the inspector's own clock. The other `timing` values are **milliseconds after `fetchStart`**. `walltime` is seconds since 1970. Use it once to place the inspector's clock on the calendar.
- **Source of a response:** `unknown`, `network`, `memory-cache`, `disk-cache`, `service-worker`, `inspector-override`.
- **Type:** `Document`, `StyleSheet`, `Image`, `Font`, `Script`, `XHR`, `Fetch`, `Ping`, `Beacon`, `WebSocket`, `EventSource`, `Other`.
- **WebSocket events:** `webSocketCreated`, `webSocketWillSendHandshakeRequest`, `webSocketHandshakeResponseReceived`, `webSocketFrameSent`, `webSocketFrameReceived`, `webSocketFrameError`, `webSocketClosed`. Frame contents are private data. Count them and leave the contents out. [proposed]

What issue #59 asks for, and where it comes from:

| Wanted | Where | Certainty |
| --- | --- | --- |
| Method, address, query values | `request` | [webkit W3] |
| Request headers as sent | `metrics.requestHeaders`, then `response.requestHeaders`, then `request.headers` | the first two are described as the ones really transmitted [webkit W3]. Order [proposed] |
| Request body | `request.postData` | optional. When it is left out, and what binary or large bodies look like: [unknown] |
| Redirects | another `requestWillBeSent` with `redirectResponse` | that it repeats the same `requestId`: [inferred] |
| Size | `metrics`, otherwise the sum of `encodedDataLength` | [webkit W3] |
| Failure | `loadingFailed`. A status of 400 or above is still a finished request | [webkit W3] |
| What set a cookie | `Set-Cookie` in `response.headers` | whether iOS shows this header, and how it joins several of them: [unknown] |

### 5.3 Response bodies

- Ask after `loadingFinished`, with the target that reported the request. If `base64Encoded` is true, decode the body.
- By default WebKit forgets stored bodies when the main page navigates, so ask soon. `Network.setClearResourceDataOnNavigate` with `clearResourceDataOnNavigate: false` keeps them, and exists only since iOS 27.0. [webkit W3, W5] Leave it out at first. [proposed]
- WebKit's main branch keeps up to 50 MB for one body and 200 MB in total, and drops the oldest first. [webkit W5] The values on a phone: [unknown].
- Failures come as error text: no such request, body dropped, or body missing. Say "body not available" and go on. [proposed]
- **The sources disagree.** The command is in every protocol file we compared, from iOS 13.0 to 27.3. The README of another tool says that Safari does not hand out bodies. [reported R12] **Whether it works on iOS 27: [unknown].**

### 5.4 Cookies

Each cookie has `name`, `value`, `domain`, `path`, `expires`, `session`, `httpOnly`, `secure`, `sameSite` (`None`, `Lax` or `Strict`) and `partitionKey`?. [webkit W3]

- WebKit collects them for the addresses of the resources in each frame of the page, not for all of Safari. [webkit W5]
- **The answer includes values, also of `HttpOnly` cookies.** Replace each value by a length range and a label as soon as it is decoded, before logs, files or agents can see it. The same goes for `Cookie`, `Set-Cookie` and `Authorization` headers, secrets in addresses, and both bodies. [proposed, from issue #59]
- **Never give the exact length of a cookie or token,** since it can hint at what kind of secret it is. Use ranges: empty, 1 to 15, 16 to 31, 32 to 63, 64 to 127, 128 or more characters. Example: "hidden, 32 to 63 characters, value A". Equal values get the same label. [proposed]
- No event says that a cookie changed. Compare two readings, and use `Set-Cookie` if it is visible.

### 5.5 Console

`Console.enable` first replays the messages collected so far, then sends new ones. [webkit W3, W5]

| Event | Fields |
| --- | --- |
| `Console.messageAdded` | `message` |
| `Console.messageRepeatCountUpdated` | `count`, `timestamp`? |
| `Console.messagesCleared` | `reason`: `console-api`, `frontend` or `main-frame-navigation` |

`message` has `source`, `level`, `text`, `type`?, `url`?, `line`?, `column`?, `repeatCount`?, `parameters`?, `stackTrace`?, `networkRequestId`?, `timestamp`?. The last but one connects an error to its request. Do not follow object references in `parameters`: that needs the `Runtime` domain.

### 5.6 `Network.enable` can succeed and stay silent

With WebKit's site isolation on, the page target answers `Network.enable` with success and reports nothing, because another part of WebKit does the work. [webkit W5] Site isolation is off by default on the main branch. The setting on iOS 27: [unknown].

If no event arrives although the owner loaded a page, say "no network events received". **Never say "no requests".** [proposed] The 27.0 and 27.3 files also list `web-page` as a target type of `Network`, which suggests sending the command to the page connection without the wrapper in that case. [inferred]

## 6. Effects on the phone and the page

| Question | Answer |
| --- | --- |
| Does listing change anything? | WebKit only collects titles and addresses. [webkit W1] |
| Does attaching reload the page? | WebKit's attach code has no reload. [webkit W4] |
| Does attaching pause the page? | Not unless a pause is asked for. [webkit W1, W4] |
| Does attaching change WebKit's state? | Developer features are switched on for that page and stay on. Extra network measurements run while attached. [webkit W4] |
| Is there a sign on the screen? | The code of the remote connection draws nothing, and a comment there says that apps have no way to read this state yet. [webkit W1] The page object keeps a count of attached inspectors. [webkit W4] Whether Safari uses it or shows a sign: [unknown] |
| Does recording slow the page? | Bodies are kept in memory and every event is sent out, so some cost is expected. How much: [unknown] |
| What does detaching do? | Turns network recording off, clears its data, lets held requests go and restores the cache setting. No reload. [webkit W5] |
| Closing the tab while attached | The session ends. [apple A1] |

**Safe order:** list, choose one page, attach, wait for the target, `Console.enable`, `Network.enable`, listen, `Network.getResponseBody` and `Page.getCookies` when needed, disable both, detach, close.

**Do not send:**

| Message or command | Why |
| --- | --- |
| `_rpc_forwardIndicateWebView:` | draws a highlight over the page |
| `WIRAutomaticallyPause`, `Target.setPauseOnStart` with true, everything in `Debugger` | can stop the page |
| `Page.reload` | loads again. A form may be sent twice |
| `Runtime.evaluate` and other `Runtime` calls | run code in the page |
| `Network.setInterceptionEnabled`, `addInterception`, all `intercept…` | hold or change requests |
| `Network.setResourceCachingDisabled`, `setExtraHTTPHeaders`, `setEmulatedConditions` | change what the page loads |
| `Network.loadResource` | makes a request of its own |
| `Page.setCookie`, `Page.deleteCookie`, everything in `Storage` that writes | changes data |
| `Page.overrideSetting`, `overrideUserPreference`, `overrideUserAgent`, `setEmulatedMedia`, `setBootstrapScript` | change the page |
| `Console.clearMessages` | deletes messages |
| anything about automation sessions | starts a controlled session. Not needed, not described here |

Keep a fixed list of allowed commands in the code, so that nothing else can be sent. [proposed]

## 7. Check on a real iPhone: example.com, 5 minutes

**The owner is present, has agreed to it, and does everything on the phone.** Preparation, not part of the 5 minutes: Web Inspector on, Safari with one normal tab on `https://example.com`, no private tabs, no inspector open on a Mac. Other tabs closed, because the page list shows their titles and addresses. The computer sends only what is listed. **Results from another iPhone do not count:** first see on this one that the service is offered and that the check-in works. Save selectors, key names, value types, sizes and times. **Do not save values,** apart from those of example.com.

| Step | Do | Learn | Stop if |
| --- | --- | --- | --- |
| 1 (30 s) | Check in, send `_rpc_reportIdentifier:` in the plain form | whether frames and the plain form are right on this service; order of the answers | no answer in 5 s, or the connection closes. Close. The wrapped form is the first thing to try in the next run |
| 2 (30 s) | Ask Safari for its listing | keys and types of a page; is a connection identifier present | example.com is not there |
| 3 (30 s) | Attach. **The owner watches the screen** | time to `Target.targetCreated`; sign, reload or pause on the screen | no target in 10 s. Detach. `Target.setPauseOnStart` with false is for the next run |
| 4 (30 s) | `Console.enable`, `Network.enable`. Wait 10 s | inner replies; that an idle page stays quiet | an error reply |
| 5 (60 s) | **The owner reloads the page by hand** | request, response, finish; `metrics`; which headers are there, by name; does the target change | no events: note it as section 5.6 and go to step 7 |
| 6 (30 s) | `Network.getResponseBody` for the page itself, `Page.getCookies` | whether bodies work; form of the cookie answer (example.com should have none) | |
| 7 (30 s) | Disable both, detach, wait 2 s, close | whether the inferred detach keys work | |
| 8 (60 s) | Connect again, list, **do not attach** | whether the page is free: no connection identifier of ours | still taken: the owner closes the tab |

Write the iOS version down with the results. Later, with separate consent: a request with a body, `Set-Cookie`, redirects, a second site in the same tab, a locked screen, and a page with much traffic.

## 8. Certain, likely, unknown

**Certain**

- The service is offered and accepts a check-in over Tailscale, in about 0.4 seconds. [observed]
- The names and types of WebKit's messages and protocol. [webkit]
- WebKit's attach code neither reloads nor pauses unless asked. [webkit]

**Likely**

- Frames, selectors and the order in sections 2 to 4. Several people report them for iOS 26 and 27, but mostly over the cable service. One report about our service, on iOS 26.4.2, got the application and page lists there and got no target after the attach, until the client was changed in two ways (section 4.1). [reported R7]
- The keys of the detach message.
- A dropped connection frees the page.

**Unknown**

- A sign in Safari while attached
- Plain or wrapped frames on our service, and whether iOS 27 splits long messages
- Whether the attach needs `Target.setPauseOnStart` with false
- Response bodies, `Set-Cookie` and request bodies on iOS 27
- Site isolation on iOS 27
- Behavior with a locked screen, private tabs, a suspended Safari and a connection that moves between networks
- Whether two sessions to two pages can share one connection

**Differences between iOS versions**

| Version | Change |
| --- | --- |
| 11 | wrapped messages, or only split ones, may have stopped working [inferred from R4] |
| 13 | commands go through `Target` [reported R12]. Type `WIRTypeWeb` became `WIRTypeWebPage` [webkit W2] |
| 13.4 | provisional targets and `didCommitProvisionalTarget` [webkit W3] |
| 16.4 | app web views must allow inspection themselves [apple A2, A3]. Console stack traces became an object [webkit W3] |
| 17 | `messagesCleared` got `reason` [webkit W3] |
| 18.4 | cookies got `partitionKey` [webkit W3] |
| 26 | attaching changed in some way: see the two repairs in section 4.1 [reported R7] |
| 27.0 | `web-page` became a target type of `Network` and `Page`; `setClearResourceDataOnNavigate` was added [webkit W3] |
| 27.3 | nothing in section 5 changed [webkit W3] |

## 9. Sources

Apple and WebKit documentation:

- A1: [Inspecting iOS and iPadOS](https://developer.apple.com/documentation/safari-developer-tools/inspecting-ios)
- A2: [isInspectable](https://developer.apple.com/documentation/webkit/wkwebview/isinspectable)
- A3: [Enabling the Inspection of Web Content in Apps](https://webkit.org/blog/13936/enabling-the-inspection-of-web-content-in-apps/)

WebKit source, main branch at `d0e8a3a41a4b`. The phone's version can differ:

- W1: `Source/JavaScriptCore/inspector/remote/`: `RemoteInspector.cpp`, `cocoa/RemoteInspectorCocoa.mm`, `cocoa/RemoteConnectionToTargetCocoa.mm`, `cocoa/RemoteInspectorXPCConnection.mm`. This is WebKit's side of the service on the phone. The service itself is not public
- W2: `RemoteInspectorConstants.h` in the same place
- W3: `Source/WebInspectorUI/Versions/Inspector-iOS-*.json`, 13.0 to 27.3, and `Source/JavaScriptCore/inspector/protocol/*.json`
- W4: `Source/WebKit/UIProcess/Inspector/`: `WebPageInspectorController.cpp`, `WebPageDebuggable.cpp`, `PageInspectorTargetProxy.cpp`; `Source/WebKit/UIProcess/WebPageProxy.h`; `Source/JavaScriptCore/inspector/agents/InspectorTargetAgent.cpp`; `Source/WebCore/inspector/`: `PageInspectorController.cpp`, `InspectorInstrumentation.cpp`
- W5: `Source/WebCore/inspector/agents/`: `InspectorNetworkAgent.cpp`, `InspectorNetworkAgent.h`, `page/PageNetworkAgent.cpp`, `InspectorPageAgent.cpp`; `Source/WebCore/inspector/`: `NetworkResourcesData.cpp`, `NetworkResourcesData.h`, `InspectorResourceUtilities.cpp`; `Source/JavaScriptCore/inspector/agents/InspectorConsoleAgent.cpp`; `UnifiedWebPreferences.yaml`

Public descriptions and logs by others. Only text and recorded messages were used:

- R1: [Taobao FED article on Safari remote debugging](https://web.archive.org/web/20240721104152/https://fed.taobao.org/blog/taofed/do71ct/webkit-remote-debug-action/), with message examples
- R2: [shyden.co.uk issue #811](https://github.com/shyden-labs/shyden.co.uk/issues/811), measurements on iOS 27.0.1 over a cable
- R3: [ios-webkit-debug-proxy issue #408](https://github.com/google/ios-webkit-debug-proxy/issues/408), a dump of received data
- R4: [ios-webkit-debug-proxy issue #208](https://github.com/google/ios-webkit-debug-proxy/issues/208), iOS 11 beta
- R5: Appium forum logs, [one](https://groups.google.com/g/appium-discuss/c/u1ropm4OEbY) and [two](https://groups.google.com/g/appium-discuss/c/NlpCuPsLq0M)
- R6: [ios-webkit-debug-proxy issue #176](https://github.com/google/ios-webkit-debug-proxy/issues/176), an application list
- R7: appium-remote-debugger [issue #497](https://github.com/appium/appium-remote-debugger/issues/497) and the description of [pull request #498](https://github.com/appium/appium-remote-debugger/pull/498), iOS 26.4.2 over the same service as ours
- R8: the description of [quern pull request #724](https://github.com/quern-dev/quern/pull/724), simulator
- R9: the description of [iphone-control pull request #36](https://github.com/Derrors/iphone-control/pull/36), iOS 27.2
- R10: the description of [quern pull request #717](https://github.com/quern-dev/quern/pull/717), simulator
- R11: the log in the description of [appium-xcuitest-driver pull request #1455](https://github.com/appium/appium-xcuitest-driver/pull/1455)
- R12: the [inspect-webkit README](https://github.com/EvanBacon/inspect-webkit)

Library: `idevice` (MIT) at the commit pinned in `Cargo.toml`, `idevice/src/lib.rs`, for the check-in and the length field.

### What was seen and not used

No source file, test, commit or diff of a similar tool was opened. Some of their content still came into view:

- **Search summaries** described parts of `webinspector.c` from libimobiledevice and from ios-webkit-debug-proxy: the wrapped form, a second key for split messages, and a workaround for large messages. The wrapped form is described above from R1 and R4, and the key for split messages from R9. The workaround is left out.
- **[A design document](https://github.com/shyden-labs/shyden.co.uk/blob/develop/docs/superpowers/specs/2026-10-16-ios-web-inspector-design.md)** from the project in R2 has a line marked as read from the source of two Appium packages. It covers the route, the frames, the wrapped form and an extra message after each one. That line is not used as a source. The extra message is left out.
- **The R2 measurements** were planned from that document. What the phone answered is their own observation.
- **`design.md` of ios-webkit-debug-proxy** shows short C examples about listening for devices. Nothing from it is used.
- **Descriptions of the go-ios pull request #878 and the appium-remote-debugger pull request #444** were read or skimmed and are not needed as sources.
- Logs in public issues contain identifiers and addresses of other people. None were copied.

Whoever implements this works from this document and does not open the links R1 to R12.
