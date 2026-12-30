# Ask by voice

[한국어](ask-by-voice.ko.md)

Dictate a request to an iPhone shortcut and listen to the reply. Keep the [host](../start/first-start.md)
running `ohand serve` and both devices connected to Tailscale.

The [voice workflow](../contributors/verification.md#coverage) still needs a device check.
Action names may differ by iOS version or language.

## What you can say

| You say | What happens |
| --- | --- |
| Only "Stop" or "Cancel", also with words such as "please" and "now" | Asks to stop everything and [take control](../access.md#take-control). Only `ohand give` on the computer returns it |
| "Status" or "What are you doing" | You hear what runs or waits, or the last answer |
| "Repeat" or "Say it again" | You hear the last answer again. Nothing is done again |
| The name of [your preset](../cli.md#your-own-presets) | It runs, without an agent |
| “Quick note buy milk” when `quick-note` takes one text | The preset types “buy milk” |
| Anything else | It goes to an agent that you allowed for this |

- **Say the exact name.** Spaces, capital letters and a mark at the end do not matter for the name.
  `good-night` is the same as "good night". A whole name wins over a shorter name followed by text.
- **For one blank, say its value after the name in the same dictation.** Leave a word break.
  The text keeps its case, internal spaces and punctuation, including a final period added by dictation.
  If you leave it out, you hear a reminder. Use the computer for two or more different blanks.
  If several presets could take the text, or none matches, the whole request can go to your chosen agent
  and its service. Avoid secrets and choose names that do not overlap.
- **What you say is a request and never an approval.** A preset with a step that asks you first does not run by voice.
  Protected apps and a locked iPhone still block input.
- **A preset that [went on not fitting its app](../cli.md#your-own-presets) does not run by voice either.** You hear that,
  and it works again after it worked once at the computer.
- **"Stop the music" stops nothing.** A short sentence that begins or ends with "stop" and says something else goes to nobody,
  unless it is the name of a preset. You hear that you can say only "stop", or your request in other words.
  "Cancel my order" is a request and goes to your agent. "Cancel that" could mean what goes on now, so it goes to
  nobody either.
- **When no agent is listening, you hear that at once.** The request waits for 5 minutes. After that it is gone, and
  nobody does it later. At most 3 requests wait.
- One connected agent gets each request. If it leaves without an answer after it did something on the iPhone, you hear that
  nobody knows whether it was done. No other agent repeats it. If the agent has several conversations, two of them can get the
  same request, and the second is told so.
- **Heard no answer? Say "status" first.** If you say the same again, nothing is done twice: you hear that it still goes on,
  or the answer that you missed. Once you heard that, saying it again does it again.
  For a preset with a blank, the text must match exactly. “Note 1-2” and “Note 12” are different requests.
- Answers are kept for 10 minutes.
- After about 8 seconds you hear that it goes on. Ask for the status later.
- What you say is not in the activity log, in events or in errors. A matching preset runs without forwarding the request.

## On the computer

Run these commands yourself on the host.

1. Take your iPhone back while you set up the shortcut.

   ```sh
   ohand take
   ```

2. Protect the Shortcuts app.

   ```sh
   ohand protected add com.apple.shortcuts
   ```

3. Unlock the iPhone and leave any protected app. To copy directly on the iPhone, run

   ```sh
   ohand ask on --iphone
   ```

   Safari opens on the iPhone. With VoiceOver, swipe right to **Copy shortcut address** and double-tap once
   within two minutes. Wait for **Address copied** before you paste. If copying fails, try the button again.
   If setup is not confirmed or you leave the page, run the command again. No camera, typing or shared clipboard is needed.

   Only this iPhone can reach the page over Tailscale. Safari may say “Not Secure” because it uses HTTP inside
   that encrypted connection. A one-use code opens the page. The key stays out of the page address and the spoken feedback.
   A confirmed copy activates the new key. Keep control until the clipboard is clear.

   If you share a clipboard, you can use `ohand ask on --copy` on the computer instead.
   Plain `ohand ask on` prints the address and its key once.
4. If an agent should get your other requests, let it. `ohand connections` lists the numbers. The command shows the name of the
   agent, and you type `yes`:

   ```sh
   ohand ask allow 1
   ```

   Then tell the agent: "Wait for request.waiting, and do what I ask for by voice."
5. Build the shortcut on the iPhone, as below. Return control only at the end of that.

An agent that you invite again is a new one, so allow it again. `ohand ask on` again makes a new address, and the old one
stops working. What waited is dropped then.

`ohand ask off` ends all of this: it drops what waits, stops a preset that you started by voice, and allows no agent any
more. `ohand ask deny 1` does it for one agent. An agent that already got a request may go on until `ohand take`.

## On the iPhone, with VoiceOver

Swipe right to go to the next item, and double-tap to activate it.

1. Open the Shortcuts app. You can tell Siri: "Open Shortcuts."
2. Find the **Add** button and double-tap.
3. Find **Add Action** and double-tap. Find the search field, double-tap, and enter "Dictate Text". Double-tap **Dictate Text**.
   It listens until you pause.
4. Find the search field again and enter "Get Contents of URL". Double-tap **Get Contents of URL**.
5. In this action, double-tap the field **URL** and paste the address.
6. Double-tap **Show More**, then **Method**, and choose **POST**.
7. Find **Request Body** and choose **JSON**. Double-tap **Add new field** and choose **Text**.
8. In the field **Key**, enter `text` in small letters. In the field **Value**, insert the variable **Dictated Text**, which is
   above the keyboard.
9. Add **Speak Text**. Select the entire result of **Get Contents of URL** as the text. Never select the address or the dictated words.
10. Find the name of the shortcut, double-tap, and choose **Rename**. Choose a name that Siri understands easily, such as
    "Helper". Double-tap **Done**.
11. Copy any other text, so that the address is no longer on the clipboard. Then run `ohand give` on the computer.
12. Run the shortcut once and say "Status". The iPhone may ask whether the shortcut may use dictation and
    connect to the address. Allow both. You should hear "Nothing is running."

**Leave out everything that gives the shortcut another input**, such as the share sheet or the clipboard. Only what you say
should get in. Do not share the shortcut, because the key is in it.

## Each time

1. Say: "Hey Siri, Helper."
2. When it listens, say what you want.

**Use headphones if you can.** Other sounds can get in while the iPhone listens, and count as if you said them.

You can also start it with a phrase of your own. In Settings, open **Accessibility**, then **Vocal Shortcuts**. Double-tap
**Set Up**, then **Continue**, choose the shortcut, and say your phrase a few times. Available languages may vary.

**After “Stop”, listen past “Stopped. You have control.”** “Nothing is held down” means no release is pending.
If a release was needed, the iPhone answered afterward. It does not report which keys or touches it sees. If you hear that
a finger or key may still be held down or the last action may not have stopped, [check the iPhone](../access.md#take-control)
before you run `ohand give`. An earlier action may already have reached the iPhone.

**If the reply says you do not or may not have control, says nothing stopped, or is missing or incomplete,**
use `ohand take` on the computer or turn off Tailscale on the iPhone.
Check that `ohand status` says "Asking by voice: works while this computer is on" before using the shortcut.

An answer of an agent begins with "Your agent says" and ends with "End of your agent's answer". Only what is outside of that
comes from `ohand`. Whether everything stopped, you only know from the answer to your own "stop".

**An agent can never get an approval this way.** If it asks you to say yes, do not. Answer in the conversation with it.

## Open your assistant when no agent listens

An assistant app is often not listening. The shortcut can then open it with the words that you need there. You do not
have to say your request twice, because the assistant gets it from `ohand`. It has to be an agent that you allowed:

1. Add `/json` to the end of the address. The answer then has two parts: `say` is to be read out, and `state` is one short word.
2. Insert **Get Dictionary Value** before **Speak Text**. Read `say` from the URL result and have **Speak Text** speak all of it.
3. Wait for speech to finish. Use **Get Dictionary Value** again on the original URL result to get `state`.
   Use **If** to do the next step only when it is `kept`.
4. Add **Copy to Clipboard** with the text "Check ohand for my request", and then **Open App** with your assistant. If your
   assistant has a link or an action that opens a conversation at once, use that instead.
5. In the assistant, paste the text and send it, or say it. The assistant has 5 minutes to get your request.

The shortcut copies only this sentence and not your request. Whether an assistant can start by itself depends on its app.

| `state` | Meaning |
| --- | --- |
| `done` | A preset did all its steps |
| `answered` | An agent answered. It may also say that it did not work |
| `started` | It goes on |
| `kept` | No agent is listening. The request waits for 5 minutes |
| `failed` | Nothing was done. A preset may have opened its app |
| `unclear` | Something may have been done. Look, or ask for the status |
| `stopped` | Listen to `say`. The last action may still be in progress |
| `told` | The answer to "status" or "repeat" |

## For agents

1. Call `iphone_wait_event` with `request.waiting`, again and again. The event does not hold what was said.
2. `iphone_next_request` gives you the request and its number. No other agent gets it. If the note says that it was given out
   before, another conversation of yours may be doing it.
3. Do it by the usual rules, and only with the tools of this server. Dictation can get words wrong, and a request approves nothing. Ask the user before you send,
   pay or delete something, in your conversation with them and never by voice. If it needs that, do not do it, and answer
   that you will ask there.
4. `iphone_answer_request` takes one or two short sentences, which are read aloud. Answer within 10 minutes.

A [hook](../reference/events.md#wait-and-hooks) for `request.waiting` can start an agent on the computer.
