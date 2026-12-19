# Mikuda: a free, open-source OpenAI Skydive alternative for Windows

[![Mikuda, a free desktop voice assistant for Windows: talk to your computer, and it does the work](site/img/share.png)](https://mikuda.ferdousmikdad.com)

**Mikuda is a voice assistant that uses your computer for you.** Say it or type it, and this AI agent clicks and types in the apps you already have, while you watch. It is free, has the MIT license, is written in Rust, and works with the AI you choose: Claude, Codex (your ChatGPT plan), Gemini, or a local model.

**[Download for Windows](https://mikuda.ferdousmikdad.com/#download)** · [Docs](https://mikuda.ferdousmikdad.com/docs) · [Mikuda and Skydive compared](#mikuda-and-openai-skydive)

> **This is a beta, for Windows 10 and 11.** Daily commands and work with Claude Code have been tried on a real computer. Many other parts are built but not tried enough: the [live tests](docs/describe/plans/live-tests.md) say which. **On a Mac** it is early: it can hear you and answer, but not use your screen yet. On Linux (Mint, X11 session) every part is built — screen, hands, safety, character, voice, files, Chrome background — but none is switched on until the [Linux live tests](docs/describe/plans/linux-live-tests.md) pass on a real computer.

## What it looks like

![Mikuda's window. Asked to find 4 YouTube videos about cats and list them in a Google Sheet, it shows each step it has done](site/img/app-chatlight.png)

*An example task. Below the chat you choose how much Mikuda may do, and which AI it uses.*

## How it works

![How Mikuda works in four steps: you say it, it understands, it does the steps on your screen, and it tells you the result](docs/images/how-it-works.png)

1. **You say it.** Hold Ctrl+Space and speak, say "Hey Mikuda", or type. Speech becomes text on your own PC, with Whisper.
2. **It understands.** "Open calculator", "zip these" or "set a timer for 10 minutes" need no AI at all, in English and in Bangla. Anything bigger goes to the AI you chose.
3. **It does it.** It looks at the screen and uses the mouse and keyboard, as you would. No plugin is needed for each app.
4. **It tells you** what it did, in words and out loud.

## You stay in control

![Four ways to stay in control: touch the mouse to pause, confirm risky steps yourself, press Esc twice to stop, say undo](docs/images/stay-in-control.png)

Deleting, paying and sending wait for your own click or key. Touching the mouse pauses Mikuda, and Esc twice stops it. All the rules are in [safety.md](docs/describe/safety.md).

## Mikuda and OpenAI Skydive

[Skydive](https://openai.com/index/meet-skydive/) is OpenAI's way to control a computer by voice, inside the ChatGPT desktop app. Mikuda does the same kind of job, as a free and open program. Checked on 19 December 2026:

| | Mikuda | OpenAI Skydive |
|---|---|---|
| Price | Free. A cloud AI uses your own plan or key | Part of ChatGPT Pro and Business Premium |
| Source code | Open, MIT license | Not published |
| AI | Claude, Codex, Gemini, a local model, or none | OpenAI's models |
| Windows | 10 and 11 | 10 (version 2004) and 11 |
| Mac | Early: hears and answers, does not use the screen yet | macOS 26 or later |
| Where | No limit by country from Mikuda | Pro: not in the EEA, the UK and Switzerland |
| Screen | Pictures and text of the screen, when a task needs them. Gemini Live gets video during a task | Live video of the whole desktop |
| Without any cloud | Everyday commands, or a local model (early) | Not offered in its docs |
| Ready for daily work | A beta by one developer | A product by OpenAI |

**Choose Skydive** if you have ChatGPT Pro or Business Premium and want the faster, more finished product. **Choose Mikuda** if you want something free and open, your own choice of AI, or everyday commands that never leave your PC.

Skydive facts are from OpenAI's [announcement](https://openai.com/index/meet-skydive/), [help page](https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows) and [docs](https://learn.chatgpt.com/docs/features/skydive). Mikuda is not connected to OpenAI. Skydive and ChatGPT are names of OpenAI.

## Install

Get the installer from [mikuda.ferdousmikdad.com](https://mikuda.ferdousmikdad.com). It needs no administrator. The beta is not signed, so Windows may warn about it. How to use Mikuda is in the [docs](https://mikuda.ferdousmikdad.com/docs).

The voice is a separate download of 564 MB: in the first setup, or in Settings > Voice, press Download under "Get the voice". Then quit Mikuda and open it again.

## What leaves your computer

- With a cloud AI (Claude, Codex, Gemini), your request, and text and pictures of your screen, go to that company. With a local model, or with no AI, they stay on your computer.
- Your voice is turned into text on your computer. Only if you choose Sarvam for Bangla does your voice go to Sarvam.
- Private mode blocks every cloud service.

## Questions

**What is Mikuda?** A free, open-source desktop voice assistant and computer-use agent for Windows. It does tasks in your own apps from one spoken or typed sentence.

**Is there a free alternative to OpenAI Skydive?** Yes, Mikuda is one. It is a beta, and it is slower and less finished than Skydive.

**Can it use Claude, ChatGPT or Gemini?** Claude through Claude Code or your own API key, ChatGPT through Codex, and Gemini Live with your own key. Claude Code is tested most.

**Can it work offline?** Everyday commands and the voice can, once the voice files are downloaded. A local model through llama.cpp is built, but early.

**Can other AI assistants use it?** Yes. `mikuda mcp` is an MCP server, so Claude Code and others can see and use the screen through Mikuda, under the same safety rules.

## Build it yourself

You need [Rust](https://rustup.rs). On Windows use the GNU toolchain. On a Mac, `sh installer/mac/build.sh` makes `Mikuda.dmg` and needs `cmake`. On Linux you also need `pkg-config`, the OpenSSL development files (`libssl-dev`) and the ALSA development files (`libasound2-dev`). `sh installer/linux/build-deb.sh` then makes a `.deb` for Linux Mint and Ubuntu.

```
cargo build --release
cargo run --release -- app
cargo run --release -- doctor
```

`doctor` says what is missing. On Windows you can also double-click `run.bat`: once opens Mikuda, again closes it. The app window needs Microsoft's WebView2, which Windows 11 has; without it, the window opens in Microsoft Edge.

To try one part at a time:

```
cargo run --release -- try instant
cargo run --release -- try voice
cargo run --release -- brain claude-code
cargo run --release -- try brain
cargo run --release -- try background
```

`try instant` and `try brain` use your real mouse and keyboard. `cargo run -- --help` lists everything.

To make the Windows installer, with [NSIS](https://nsis.sourceforge.io) 3 installed, and then the website with the installer in it:

```
powershell -NoProfile -ExecutionPolicy Bypass -File installer\build.ps1
node site/build.cjs
```

## Plans

- [What Mikuda will be](docs/describe/README.md)
- [Phases and progress](docs/describe/plans/roadmap.md)

## License

MIT, see [LICENSE](LICENSE). The libraries Mikuda uses and their notices are in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
