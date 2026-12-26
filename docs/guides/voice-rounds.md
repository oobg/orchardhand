# Ask several times in one shortcut

This needs the computer running `ohand serve`. Start the shortcut yourself. Dictate one request, listen to the answer, then dictate the next.
Say **Stop** to take control of the iPhone. Choose **End** to close just this voice session.

**Only tested with a pretend iPhone.** The shortcut steps, action names, dictation and playback
have not been checked on an iPhone. Keep your [shortcut for taking control](../access.md#from-the-iphone)
available separately. While the shortcut waits for an answer or reads one aloud, it cannot hear
**Stop**. Use the separate shortcut to take control immediately.

## Build the shortcut

Follow [Ask by voice](ask-by-voice.md) to protect Shortcuts, get the address and choose which agents may
answer. Keep the original shortcut for single requests. Make a second one with no input from other apps,
the clipboard or an automation. Do not share it. The address contains your key.

Use **Get Contents of URL** with **POST** and a **JSON** body for each call below. Append `/rounds`
to the original address, without `/json`. Use **Get Dictionary Value** to read each reply.
Give the **entire** `say` field to **Speak Text**. Never read the address, session ID or dictated words.
Wait for the full reply before checking `active`, even after **Stop**. If `active` is false or the
call fails, stop the shortcut. Never retry by starting a session automatically.

1. Send just the text field `action` set to `start`. Save `session` from the reply in a variable
   for this run only. If it is missing, stop.
2. Add **Repeat** for the maximum number of requests you want to make. In the loop use **Choose from Menu**
   with **Ask** and **End**. These labels are yours to choose.
3. For **Ask**, use **Dictate Text**. Send the fields below and listen to the reply before the loop repeats.

   | Field | Type | Value |
   | --- | --- | --- |
   | `action` | Text | `ask` |
   | `session` | Text | The variable saved at the start |
   | `turn` | Number | Repeat Index, starting at 1 |
   | `text` | Text | Dictated Text |

4. For **End**, send just `action` set to `end` and the same `session`. Listen to the reply and stop
   the shortcut. Do the same after the last repetition.

## What to listen for

After **Stop** or **멈춰**, listen all the way through the release warning.
If a finger or key may still be held down or the last action may not have stopped, check the iPhone
before returning control. If the reply is incomplete or control is uncertain, use the
[stop instructions in English](ask-by-voice.md#each-time) or [Korean](ask-by-voice.ko.md#쓸-때).

- **Ready** means the shortcut can ask. Only one voice session can be open. Each turn number works once.
- **Still waiting** means the last request has no answer yet. Say **Status** on the next turn.
  While it waits, another request is not queued. If the answer arrived in the meantime, you hear
  that answer first. Say the new request again after you hear the answer.
- If you already asked in the other shortcut and have not heard the result, use **Status** there.
  Asking here will neither repeat that work nor read its answer.
- Only send the final **Dictated Text**. A close preset name prompts you to say the full name.
  Neither the preset nor an agent runs for a near match.
- Say **Correction** to withdraw a request and close the session. This word, or the Korean words
  “정정”, “정정할게”, “아니” and “아니야”, must stand alone or be a separate word in your dictation.
  Check what already happened before starting again. Use **Stop** to halt agents too.
- **Repeat** reads the last result in this session. An agent's words still have the
  [spoken introduction and ending](ask-by-voice.md#each-time). Dictation never approves an action.
  The same preset checks, permissions and protected apps apply.
- **Voice session ended** means its waiting request and answers are gone. A step already sent may have
  arrived. Ending a session cannot recall a request an agent has already received or guarantee
  that the agent stops. To stop agents too, say **Stop** when the shortcut is listening or use the
  separate shortcut for taking control.

After **120 seconds** without a new turn the server closes the session, even with a request pending.
It also closes it when you take control, the voice key changes, the server notices a lost iPhone connection,
the agent handling a request loses access, or a waiting shortcut disconnects. A reconnect cannot resume it.

Simply quitting Shortcuts between calls sends no message. Use **End** before leaving. If you hear no
answer, use the separate shortcut or take control at the computer. Do not assume anything stopped.

The server receives only the dictated text and the fields above. It keeps the session in memory.
As with single requests, an agent that takes a request and its provider receive the text.

The session rules come from the owner's feature request. The shortcut uses the existing
[voice request format](ask-by-voice.md#open-your-assistant-when-no-agent-listens) and adds the fields above.
