# `ohand setup`

Connects your iPhone, one step at a time. Run it again at any time: it looks at how things are and does only what is
missing.

```sh
ohand setup
```

It goes through these steps:

1. Tailscale is on, on this computer.
2. Your iPhone is in Tailscale and online.
3. The iPhone is paired. If not, you type a code of 6 digits on the iPhone. Both have to be on the same Wi-Fi for this.
4. The iPhone that was paired is found in Tailscale and saved, as with `ohand use`. If you have several iPhones or iPads,
   it takes the one that proves to be the paired one. The same check finds a saved iPhone that came back with a new address.
5. Developer Mode is on and Apple's developer image is there.
6. It looks at the screen once. The picture is not kept.

When you have to do something, it says one thing, and where it is on the iPhone. In a terminal it then waits until you
press Return, and goes on. Without a terminal it ends with exit code 1. Run it again afterwards. Only for the code it waits
up to 5 minutes in both cases.

It does not start a server or invite an agent yet ([#111](https://github.com/oobg/orchardhand/issues/111)).

## What it keeps

The pairing is a file named `pairing-1.plist` in the folder of `ohand`, readable only by you. **Anyone with this file can
control the iPhone.** It is never shown and never written over. If setup ends after the pairing and before the
iPhone was found, the next run uses that file, so you type the code only once.

`ohand setup --pair-again` makes a new pairing in a new file, for example after the iPhone was erased. The old file stays.
If the file with the saved iPhone is damaged, this repairs it. `ohand` then cannot tell if you had set up a proxy, says so,
and connects without one. If that ends before the iPhone was found, the next run asks first. Without a terminal it stops
there.

It needs no administrator rights, changes no settings, and starts nothing with the computer.

## What it cannot do

- If Developer Mode is missing in Settings, the cable is needed once:
  [`ohand pair --show-developer-mode`](../start/connect.md#1-turn-on-developer-mode).
- It does not take `--host`, `--pairing-file`, `--runner` or `--proxy`, or their environment variables. Use [`ohand pair` and `ohand
  use`](../start/connect.md) for those. An iPhone that is saved with a proxy is only checked.
- While `ohand serve` runs, it checks nothing and pairs nothing.
- It pairs over Wi-Fi only. For the cable, use `ohand pair --cable`.

**How it was tested:** only with a pretend iPhone, a pretend pairing and a stand-in for the `tailscale` command. Not yet
with a real iPhone or a screen reader.
