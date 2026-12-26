# Set up without looking at the screen

This page is for one person alone, with VoiceOver on the iPhone and a screen reader on the computer. It has no
pictures, and no step depends on color or on a place on the screen.

**The short way is [First start](first-start.md) with `ohand setup`.** It says one or two sentences at a time and what to do on the
iPhone, waits until that is done, and helps you invite your agent. Press Return to hear the pairing step again.
At the invitation, type `c` and press Return to copy it on the computer. We have not tried setup with a screen reader.

If the agent tells you it left 7 alone in Calculator, listen for the message about waiting for input.
Type `k` and press Return to skip the wait. This leaves input unconfirmed and the agent connected.
Wait for the next question before typing another answer.

The first setup invitation asks your agent to try a tap in Calculator. With VoiceOver on, skip the optional tap
check. For an agent that can only read, press Control-C before making the invitation, run `ohand serve`,
then run [`ohand invite --only see`](../access.md#invite-an-agent) in another terminal.
The rest of this page is the way by hand.

Some steps end with a note:

- "Not checked" means that nobody has done this step with VoiceOver on a real iPhone.
- "Worked without VoiceOver" means that it was done on a real iPhone by someone who looked at the screen.

Button names are in English, as Apple and Tailscale write them. Your iPhone says them in its own language, and a name
can differ a little.

## Before you start

You need:

- An iPhone with iOS 27 or later and a passcode. The iPhone 18 family is not supported yet.
- A computer with [`ohand` installed](install.md).
- The iPhone and the computer on the same Wi-Fi, for step 3 only.
- A [Tailscale](https://tailscale.com) account, with Tailscale running on the computer.

If VoiceOver is off, tell Siri: "Turn on VoiceOver."

On the computer, `ohand --plain` prints [no columns](../cli.md#output-for-screen-readers). Not checked with a screen reader.
`ohand listening on` turns that on for all commands in your terminal, and `ohand setup` asks for it at the start.

These [VoiceOver gestures](https://support.apple.com/guide/iphone/use-voiceover-gestures-iph3e2e2281/ios) are enough
for this page:

- Next item: swipe right with one finger. Previous item: swipe left.
- Activate the item you just heard: double-tap.
- Scroll down one page: swipe up with three fingers.
- Hear the whole screen: swipe up with two fingers.
- Go back, or close a message: move two fingers back and forth three times quickly.

You can keep Screen Curtain on. Not checked.

## 1. Turn on Developer Mode

1. Open Settings. You can tell Siri: "Open Settings." Not checked.
2. Swipe right until you hear "Privacy & Security", then double-tap. Not checked.
3. Swipe right until you hear "Developer Mode", then double-tap. It comes under the heading "Security", late on this
   screen. Not checked.
4. Swipe right until you hear "Developer Mode" as a switch that is off, then double-tap. Not checked.
5. A message warns that this makes the iPhone less secure. Swipe right to "Restart" and double-tap. The iPhone
   restarts. Not checked.
6. Wait until the iPhone has started, then unlock it with your passcode. Not checked: if VoiceOver speaks on its own
   by then, and how you can tell that the iPhone is ready.
7. A second message asks if you want to turn on Developer Mode. Swipe right to "Enable" and double-tap. Then enter
   your passcode. Not checked.

**If you do not hear "Developer Mode" in step 3:** Apple says that it can be missing until a computer has started to
pair with the iPhone. Connect the iPhone by cable, unlock it, and run `ohand pair --show-developer-mode` on the computer.
If the iPhone asks whether to trust this computer, choose "Trust". Then start again at step 1.
If you chose not to trust it before and the question does not come back, unplug the cable and plug it in again.
Not checked: if the entry then appears ([#66](https://github.com/oobg/orchardhand/issues/66)).

## 2. Connect the iPhone to Tailscale

1. Install Tailscale from the App Store and open it. Not checked.
2. Find "Get Started" and double-tap. Not checked.
3. iOS asks if Tailscale may add a VPN configuration. Allow it, and enter your passcode if iOS asks. Not checked.
4. Tailscale asks to send notifications. Allow them, because they tell you when you have to log in again. Not checked.
5. Find "Log in", double-tap, and log in with the same account as on the computer. Not checked.

Now get the iPhone's address on the computer. This prints every device on a line of its own, with the address first
and then the name:

```sh
tailscale status
```

On a Mac, the command may only be inside the app. If `tailscale` is not found, write
`/Applications/Tailscale.app/Contents/MacOS/Tailscale` instead of it, here and below.

The iPhone's address starts with `100.` and has four numbers. To get it alone, give the iPhone's name:

```sh
tailscale ip -4 <name of the iPhone>
```

## 3. Pair the iPhone with the computer

You move between the computer and the iPhone here. Read this step to the end first.

**When the code is there, you have 2 minutes to enter it.** You have to choose the button within 5 minutes after you started
the command. If the time runs out, nothing is saved, and you start again.

1. On the iPhone, open Settings, "Privacy & Security", and then "Developer Mode". Stay there. The list of devices should
   be on that page. Not checked.
2. On the computer, run:

   ```sh
   ohand pair ~/iphone.plist
   ```

   It prints a few lines. The last one is "Waiting for 5 minutes. Press Control-C to cancel." If the computer asks
   whether the terminal may find devices on the local network, allow it. Not checked.
3. On the iPhone, swipe right until you hear "Pair with orchardhand", then double-tap. It was in English on a Korean iPhone too. Only
   "orchardhand", in the list of paired devices, is an old pairing. Leave that alone. Worked without VoiceOver.
4. The iPhone asks if you want to pair with orchardhand. Confirm it. If it then asks for the passcode of the iPhone, enter
   it on the iPhone, never on the computer. Worked without VoiceOver.
5. On the computer, read the new last line. It begins with "Code:", then come six digits with spaces between them, so
   that you hear them one by one. Not checked.
6. On the iPhone, enter the six digits. With VoiceOver, find a digit and double-tap it, or use the way of typing that
   you have set. Not checked: if the iPhone goes on by itself after the sixth digit, and if it says that the code was
   right.
7. On the computer, read the last line:
   - **"Saved. Anyone with this file can control the iPhone, so keep it private."** It worked.
   - **"That code was wrong. Choose "Pair with orchardhand" on the iPhone again to get a new one."** Go back to 3 and use the new
     code. After three wrong codes, the command ends.
   - **"nobody typed the code in time, nothing was paired"**. Start again at 2.
   - **"the iPhone ended the pairing before it was finished"**. Start again at 2.
   - **"no iPhone paired in time. Check that it is on the same Wi-Fi as this computer"**. Check the Wi-Fi on both.
     Guest networks often keep devices apart.

The file `iphone.plist` is a key to your iPhone. Do not send it to anyone.

If it does not work over Wi-Fi, connect the cable and run `ohand pair --cable ~/iphone.plist`. The iPhone may ask you
to allow it. Not checked.

## 4. Check the connection

1. Unlock the iPhone and leave it on Wi-Fi.
2. On the computer, save your iPhone's address and the file. You do this once:

   ```sh
   ohand use <iPhone Tailscale IP> --pairing-file ~/iphone.plist
   ```

   It says: "Saved. Commands without options now use this iPhone."
3. Check the connection:

   ```sh
   ohand status
   ```

4. **"Connected from this computer."** means that the iPhone answered. To check screen reading without hearing
   private text, open an unprotected app and run [`ohand status --read`](../reference/status.md#before-inviting-an-agent).
   **"connected, The iPhone is locked."** means that it can be reached, and you only have to unlock it.
   Not checked on a real iPhone. The lines after it say one fact each, such as "Battery: 83%, charging".

The first time after a restart it takes longer. You read "Mounting Apple's developer disk image, needed after every
restart...". Keep the iPhone unlocked. This took 71 seconds the one time it was measured.

Then try a change that you can hear. This opens Calculator:

```sh
ohand open com.apple.calculator
```

VoiceOver should say something from Calculator. Not checked.

**Leave out `ohand tap` for now while VoiceOver is on.** With VoiceOver, one tap only selects an item. What a tap from
`ohand` does then is not checked ([#55](https://github.com/oobg/orchardhand/issues/55)).

## 5. Hear what is on the screen

These commands were only tried with a pretend iPhone, and not while VoiceOver is on.

- **In a few sentences:** `ohand screen --summary` says which app it is and what can be done there. With `--speak` after
  it, the computer reads it aloud, and everybody near it hears that. [More](../cli.md#in-a-few-sentences)
- **All texts and buttons:** `ohand screen`, one on each line.
- **Tap something by its name:** `ohand tap --name "Save"`. No picture is needed. It is a tap like any other, so what is
  said about VoiceOver above counts here too. [More](../cli.md#tap-by-name)
- **What your commands and agents do:** `ohand events --speak` says it aloud until you press Control-C.
  [More](../reference/events.md#spoken)
- **Buttons without a name:** `ohand check` finds them on the open screen. [More](../check.md)

## 6. When the connection is lost

Run `ohand status`. The first line says what went wrong, and the line that begins with "Next:" says what to do. The list
below says more about the first line. `ohand status --verbose` also says each step
on a line of its own, so you hear how far it got.

- **"The iPhone is locked. Unlock it to continue."** Unlock it. The command waits up to 10 minutes and then goes on by
  itself.
- **"timed out"** or **"it did not answer in time"**. The iPhone does not answer. Wake it and unlock it, open the
  Tailscale app and check that it is connected. Then try again.
- **"connection refused"**. Connect the iPhone to Wi-Fi. iOS refuses new connections on cellular data. You can tell
  Siri: "Turn on Wi-Fi."
- **"turn on Developer Mode in Settings > Privacy & Security"**. Do step 1 again.
- **"the first connection worked, but not the second one"**. The iPhone's Wi-Fi is fine. Often a proxy or a firewall
  on the computer's side is the reason. The same is true if you hear "the tunnel" before "it did not answer in
  time".
- **"this pairing file was made before ohand could check that it talks to your iPhone"**. The file is too old. Pair
  again as in step 3, with a new file name.
- **"whatever answered is not the iPhone that was paired"**. Check the address with `tailscale status`. Pair again only
  if you erased the iPhone.
- **"whatever answered refused the connection before it proved that it is your iPhone"**. Check the address. Do not
  pair again because of this.
- **"this pairing was refused"**. If you removed the pairing on the iPhone, pair again as in step 3.
  Not checked: if a real iPhone answers this way.
- **"other users can open the pairing file"**. Run the `chmod` command that the message ends with.
- **"cannot open the pairing file"**. The file is not where you said. Check its name and folder.
- **Another message, or the same one again.** Restart the iPhone, unlock it once with the passcode, and wait a minute.
  After a restart, nothing can reach the iPhone until you unlock it.

`ohand pair` never replaces a file, so use a new file name each time. After a new pairing, run `ohand use` again with
the new file.

How long an iPhone can be reached after it goes to sleep is not checked
([#78](https://github.com/oobg/orchardhand/issues/78)).

## Stop it yourself

**On the computer,** run these two commands in this order:

```sh
ohand take
ohand stop
```

1. `ohand take` refuses every new command on this computer from then on, also your own, until you run `ohand give`. It
   also stops what runs. If it ends with an error, something may still be held down on the iPhone. New commands are
   refused even then. [What to do then](../access.md#take-control)
2. `ohand stop` closes the connection, which also ends what still runs. It says "Closed the connection." or "No
   connection was open."

If you use `ohand serve`, run only `ohand take`. It waits until everything has stopped.

**On the iPhone,** turn off Tailscale in its app. Then nobody can reach the iPhone over Tailscale, and a command that is
running fails. An input that has already arrived cannot be taken back. Not checked with VoiceOver.

A computer that is paired may still reach the iPhone on the same Wi-Fi or over the cable. Where iOS lists the pairings
and how to remove one is not checked.

Next: read [Safety](../safety.md). To let an agent with its own cloud computer use the iPhone, go on with [Use a cloud
agent](../guides/cloud-agent.md).
