# Linux live tests (N9)

All on a real Linux Mint computer, in an X11 session, one step at a
time. Install the `.deb` (`sudo apt install ./mikuda_0.1.0_amd64.deb`)
or run `target/release/mikuda` from the Mikuda folder. Only one Mikuda
may run at a time.

Result: ✅ passed · ❌ failed (see the log) · ⏭ skipped · blank: not done yet

First, in a terminal:

```
echo $XDG_SESSION_TYPE   # must say x11; if it says wayland, log out and
                         # choose the X11 session
mikuda doctor
```

## Linux abilities

Each one switches on only after its steps pass. None is on yet.

| Ability | Needs |
|---|---|
| `watch_user` | 3 |
| `see` | 5 |
| `control` | 5 to 9 |
| `browse` | 18 |

## See and hands

| # | Run | Look for | Result |
|---|---|---|---|
| 1 | `mikuda doctor` | Monitors and Picture fine; microphone and speakers found | |
| 2 | `mikuda windows` | The open windows, the front one marked | |
| 3 | `mikuda watch`, then move, click, scroll, type letters, press Esc | Each shows as "User". Letters never named; Esc named | |
| 4 | `mikuda try screen-text` with a normal app in front | Its buttons and fields, with places | |
| 5 | `mikuda try notepad` (opens the text editor), hands off | It types "Hello from Mikuda. বাংলা 😀" correctly | |
| 6 | `mikuda try long`, then press a key while it types. Again 3 times: a click elsewhere, a scroll, a mouse move | Each pauses at once | |
| 7 | `mikuda try drag`, press Esc twice during a drag. Then type a letter | Stops. Nothing stuck | |
| 8 | `mikuda try ask` three times: click Confirm / click Cancel / do nothing | Confirm types; Cancel and time over type nothing. Tab alone also answers; a program's fake Tab does not | |
| 9 | With two monitors, or display scaling above 100% | Clicks land where they should | |

## Character, bar, cursor

| # | Run | Look for | Result |
|---|---|---|---|
| 10 | `mikuda demo` | Character and bar look right on Cinnamon; transparency blends, no black boxes | |
| 11 | Take a screenshot with Mikuda on screen | Mikuda's own picture does not contain Mikuda | |
| 12 | Click through the drawing; click the character | The click reaches the app under the drawing; the character takes its click | |
| 13 | Type in the bar, Bangla and emoji; press Enter | The words arrive; Enter sends only from a real hand | |

## Voice

| # | Run | Look for | Result |
|---|---|---|---|
| 14 | Hold the talk key (Ctrl+Space unless changed) and speak Bangla, then English | It hears; check the talk key does not fight the Bangla input method | |
| 15 | Let it answer out loud | Kokoro voice plays on the chosen speakers; talking over it cuts it | |
| 16 | Voice ID: teach it a voice, then speak again | It knows who is speaking | |

## Desktop

| # | Run | Look for | Result |
|---|---|---|---|
| 17 | Save an API key in settings; restart Mikuda | The key is still there (GNOME Keyring) | |
| 18 | Add the Chrome add-on when asked; use Background | The helper is registered; background work runs without a window | |
| 19 | Turn on "start with the system"; log out and in | Mikuda starts by itself | |
| 20 | Ask it to trash a file, then to bring it back | The file goes to the trash and returns | |
| 21 | Open Mikuda from the menu icon; open it again | The app window opens; the second start does not make a second Mikuda | |

## Known limits on Linux

- Wayland sessions are not supported yet; use X11.
- A program's fake click cannot be proved physical on X11, so Confirm
  is a little weaker than on Windows. Tab and Enter are checked
  against the watcher's record.
- Screen recorders see Mikuda's character; only Mikuda's own pictures
  hide it.
- What is selected in Nemo cannot be read; name the files instead.
- The app window opens in the browser, like on a Mac.
