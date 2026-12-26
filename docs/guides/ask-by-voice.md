# Ask by voice

[한국어](ask-by-voice.ko.md)

Say what you want to a shortcut on the iPhone and hear the answer. You do not need to see the screen.

> **Not tried with a real iPhone, VoiceOver or the Shortcuts app.** Only the server was tested with a pretend iPhone.
> Steps marked "Not checked" have not been tried here. Names marked with * are not from Apple's guide, so yours can differ.

## What you can say

| You say | What happens |
| --- | --- |
| Only "Stop" or "Cancel", also with words such as "please" and "now" | Asks to stop everything and [take control](../access.md#take-control). Listen to the whole reply |
| "Status" or "What are you doing" | You hear what runs or waits, or the last answer |
| "Repeat" or "Say it again" | You hear the last answer again. Nothing is done again |
| The name of [your preset](../cli.md#your-own-presets) | It runs, without an agent |
| Anything else | It goes to an agent that you allowed for this |

- **A preset runs only when you say its exact name.** Spaces, capital letters and a mark at the end do not matter, and
  `good-night` is the same as "good night". For a name that is only similar, you hear that name, and nothing runs.
- **What you say is a request and never an approval.** A preset with a step that asks you first does not run by voice.
  Neither does one that needs a text yet. Protected apps stay protected.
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
- Answers are kept for 10 minutes.
- After about 8 seconds you hear that it goes on. Ask for the status later.
- What you say is not in the activity log, in events or in errors. The agent and the service behind it get it.

## On the computer

`ohand serve` has to run, and Tailscale has to be on.

Only you run these commands, not an agent.

1. Take control, so that no agent uses the iPhone while the address is there:

   ```sh
   ohand take
   ```

2. Protect the Shortcuts app, so that no agent can change the shortcut or ask in your name:

   ```sh
   ohand protected add com.apple.shortcuts
   ```

3. Get the address for the shortcut:

   ```sh
   ohand ask on --copy
   ```

   It puts one address on the clipboard, with the key in it. If your Mac and your iPhone share the clipboard, you can paste
   it on the iPhone right away. Without `--copy`, the command prints the address.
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

Swipe right to go to the next item, and double-tap to activate it. Not checked: all of these steps.

1. Open the Shortcuts app. You can tell Siri: "Open Shortcuts."
2. Find the **Add** button and double-tap.
3. Find **Add Action** and double-tap. Find the search field, double-tap, and enter "Dictate Text". Double-tap **Dictate Text***.
   It listens until you pause.
4. Find the search field again and enter "Get Contents of URL". Double-tap **Get Contents of URL**.
5. In this action, double-tap the field **URL** and paste the address.
6. Double-tap **Show More**, then **Method***, and choose **POST**.
7. Find **Request Body** and choose **JSON***. Double-tap **Add new field*** and choose **Text***.
8. In the field **Key***, enter `text` in small letters. In the field **Value***, insert the variable **Dictated Text***, which is
   above the keyboard.
9. Add **Speak Text***. Select the entire result of **Get Contents of URL** as the text. Never select the address or the dictated words.
10. Find the name of the shortcut, double-tap, and choose **Rename**. Choose a name that Siri understands easily, such as
    "Helper". Double-tap **Done**.
11. Copy any other text, so that the address is no longer on the clipboard. Then run `ohand give` on the computer.
12. Run the shortcut once and say "Status". The iPhone may ask whether the shortcut may use dictation and
    connect to the address. Allow both. The names of these buttons are not checked. You should hear "Nothing is running."

**Leave out everything that gives the shortcut another input**, such as the share sheet or the clipboard. Only what you say
should get in. Do not share the shortcut, because the key is in it.

## Each time

1. Say: "Hey Siri, Helper."
2. When it listens, say what you want.

**Use headphones if you can.** Other sounds can get in while the iPhone listens, and count as if you said them.

You can also start it with a phrase of your own. In Settings, open **Accessibility**, then **Vocal Shortcuts**. Double-tap
**Set Up**, then **Continue**, choose the shortcut, and say your phrase a few times. Not checked: which languages this works in.

**After “Stop”, listen past “Stopped. You have control.”** “Nothing is held down” confirms the release. If you hear that
a finger or key may still be held down or the last action may not have stopped, [check the iPhone](../access.md#take-control)
before you run `ohand give`. An earlier action may already have reached the iPhone.

**If you hear that you may not have control, the stop failed or you missed any of the reply, assume agents may still be working.**
Use `ohand take` on the computer, or turn off Tailscale on the iPhone.
**An answer counts only while `ohand status` says "Asking by voice: works while this computer is on".** While
`ohand serve` does not run, another program on that computer could answer in its place, and would get the address and what
you say.

An answer of an agent begins with "Your agent says" and ends with "End of your agent's answer". Only what is outside of that
comes from `ohand`. Whether everything stopped, you only know from the answer to your own "stop".

**An agent can never get an approval this way.** If it asks you to say yes, do not. Answer in the conversation with it.

## Open your assistant when no agent listens

An assistant app is often not listening. The shortcut can then open it with the words that you need there. You do not
have to say your request twice, because the assistant gets it from `ohand`. It has to be an agent that you allowed:

1. Add `/json` to the end of the address. The answer then has two parts: `say` is to be read out, and `state` is one short word.
2. Insert **Get Dictionary Value** before **Speak Text***. Read `say` from the URL result and have **Speak Text*** speak all of it.
3. Wait for speech to finish. Use **Get Dictionary Value** again on the original URL result to get `state`.
   Use **If*** to do the next step only when it is `kept`.
4. Add **Copy to Clipboard*** with the text "Check ohand for my request", and then **Open App*** with your assistant. If your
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
