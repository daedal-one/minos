# One assistant: setup, models, voice and coding agents

**Status:** Proposal. Only section 5 (mise) is implemented.
**Related:** [ux-architecture.md](./ux-architecture.md) · [minosd-protocol.md](./minosd-protocol.md) · [harness-adapter-spec.md](./harness-adapter-spec.md) · [agentshell-architecture.md](./agentshell-architecture.md)

## 1. Where we are

MinOS has two assistants that share a name and little else.

| | COSMIC (`minos-launcher`) | AgentShell (`minosd`) |
| :--- | :--- | :--- |
| Runs a request | In the launcher process (`agent.rs`, `llm.rs`): one model call, at most one tool call | In `minosd` through `minos-harness`: a full agent turn in a sandbox |
| Model | Gemini, Claude or an OpenAI-compatible API | Whatever the installed harness uses; the mock if none is installed |
| Credentials | `~/.config/minos/agent.json` | `~/.config/minos/agent-credentials/<harness>.env` |
| History | `ChatStore` in the launcher | Bubbles and `trace.jsonl` |
| Voice | whisper.cpp `tiny.en` (English only) and an English Piper voice, downloaded on first use | A microphone level animation; nothing is transcribed |

`minosd-protocol.md` already says the launcher dispatches into `minosd`, but its `minosd_bridge.rs` has no caller. The assistant's settings are also written twice, in the launcher and in the COSMIC Settings patch. A local model cannot be used without typing a made-up API key, because the launcher treats an empty key as "not set up".

## 2. Target

`minosd` owns the assistant. COSMIC and AgentShell are two views of it: the same conversation, settings, voice and approvals, whichever session is open.

```text
 COSMIC launcher + drawer ─┐                    ┌─ built-in assistant ── cloud API or local model
 COSMIC Settings ──────────┼── minosd ──────────┤
 AgentShell ───────────────┘   (config, history,└─ installed harnesses ─ Claude Code, Codex, Gemini, OpenCode
                                voice, approvals)
```

- **Built-in assistant.** `agent.rs` and `llm.rs` move from the launcher into `minos-harness` as a new kind, `assistant`, with a real multi-step tool loop. It is always present, so a fresh install answers without any harness.
- **One conversation.** The assistant is a permanent bubble. The COSMIC drawer shows that bubble; AgentShell shows it next to the others. Existing `ChatStore` history is imported once.
- **Fast answers stay fast.** App, file, window and calculator results never leave the launcher.
- **Handing over.** The assistant can start a bubble on an installed harness ("fix this repository") and follow it.
- **Our own harness is undecided.** Whatever we choose, Hermes included, takes the `assistant` slot behind `HarnessAdapter`; nothing else here depends on it. `dsh` is left out of setup until then.

### Settings

One file, `~/.config/minos/ai.json` (`0600`), written only by `minosd`, replaces `agent.json`:

```json
{
  "enabled": true,
  "brain": { "kind": "cloud", "provider": "claude", "model": "…" },
  "voice": { "mode": "split", "language": "it", "offload": true },
  "default_harness": "claude-code"
}
```

`brain.kind` is `cloud`, `local` or `custom` (an OpenAI-compatible address, key optional). Keys live in `agent-credentials/`, one file per provider. The UI can set, test and remove a key but never read it back. New trusted-UI-only methods: `minosd.ai.get`, `.set`, `.test`, and `minosd.component.list`, `.install`, `.cancel`, `.remove`.

## 3. Setup

First boot runs before the user's encrypted home exists, so it cannot store keys or models. AI setup is a **Welcome** window at the first login, in either session. It can be skipped at any step and reopened from Settings, which uses the same screens.

1. **Choose a brain.** *Cloud*: pick a provider, paste a key, test it. *On this computer*: one recommended model that fits the memory and GPU, its download size, and "Show others". *Not now*: the launcher works without AI.
2. **Choose a voice.** Off, or on, with the language preselected from the system. The choices are in section 4.
3. **Coding agents.** A checklist: Claude Code, Codex, Gemini CLI, OpenCode. Nothing is preselected.
4. **Review.** Everything to be downloaded, with sizes, free space and licences, and one button. Downloads continue in the background, resume after a restart, and are checked against pinned hashes. The assistant is usable as soon as its own part is ready.

A machine that joins an existing UXP fabric gets the same choices prefilled. Keys and models are not copied.

## 4. Local models and voice

One runtime, `llama.cpp`, serves both local language models and LFM3-Audio. `minosd` starts it on demand on a private socket or an authenticated loopback port, and stops it when idle. It supports LFM3-Audio from v0.8.0; our nixpkgs has 1.1.0.

| Voice option | Download | Languages | Notes |
| :--- | :--- | :--- | :--- |
| **LFM3-Audio-2B** | about 1.4 GB (`Q4_K_M` model 1.1 GB, `Q8_0` audio part 0.3 GB) | Listening and speaking in 18, Italian included | One model hears and speaks; the chosen brain does the thinking |
| **Whisper + Piper** | Depends on language; about 140 MB for today's English pair | Per model and voice | For small machines. Must stop being English only |

**LFM3-Audio is not the brain.** Its direct speech-to-speech chat supports English only, and Liquid does not recommend it for complex multi-step reasoning. The default is therefore *split*: LFM3-Audio transcribes, the brain answers, LFM3-Audio speaks. A *direct* mode for English can come later, passing anything that needs tools or thought to the brain.

**Open before shipping it:**
- Licence: LFM Open License v1.0 does not license commercial use by a legal entity with annual revenue of USD 10 million or more. The user downloads it from Liquid and sees this on the review screen. Whether MinOS may offer it by default needs a legal answer.
- Speed: published latency figures are Liquid's own, and the hardware we care about is unmeasured. Measure first reply, memory and Italian accuracy on an ARM and an x86 machine before making it the recommended choice.

Voice capture and playback move from the launcher into a component `minosd` runs, so AgentShell gets the same voice. A spoken "yes" keeps today's limits: it never approves an action that asks for the password.

## 5. Tools and coding agents: mise

mise ships under its own name (`minos.devTools`); there is no MinOS wrapper. People use it directly for tools and runtimes, and Welcome uses it to install coding agents.

Implemented: mise built without Python or Perl, `nix-ld`, defaults in `/etc/mise` (precompiled runtimes; project configs trusted by content, not by path), and mise's folders read-only to commands from paired devices.

| Harness | mise source | Needs |
| :--- | :--- | :--- |
| Claude Code | `aqua:anthropics/claude-code`, SHA-256 | `nix-ld` |
| Codex | `aqua:openai/codex`, Sigstore signature | nothing: static |
| OpenCode | `npm:@opencode/cli` with our mise 2026.11.6; newer mise uses GitHub releases with attestations | nothing extra seen |
| Gemini CLI | `npm:@google/gemini-cli` | Node, and `allow_builds=[]` |

Tried on 2026-12-29 on ARM with mise 2026.11.6, `nix-ld` and the defaults above: all four install and print their version, as do ripgrep, fd, fzf, bat, gh, uv, node, python, go and neovim. No agent turn was run. `mise use gemini-cli` itself fails, because it compiles two native add-ons and MinOS has no C compiler; `npm:@google/gemini-cli[allow_builds=[]]` skips them and works. Installs must run one at a time: parallel `mise use -g` calls fail on the shared config file. Codex, OpenCode and Claude Code take 335 to 501 MB each, which the review screen should show.

Still missing, because `minosd` searches only system paths and the agent sandbox hides the home:

1. `minosd` keeps its own list of harness versions we have tested, installs them with mise, and records the resolved program path. It does not use whatever version a project selects.
2. `minos-sandbox` mounts that one version's folder (for Gemini CLI, Node's too) and the `nix-ld` loader, read-only. mise, its configuration and other tools stay outside.
3. If the chosen harness is missing, AgentShell says so and offers to install it. It must not fall back to the mock, or silently to another harness, as it does now.

## 6. Order of work

1. **Harnesses run:** the three items above. Small, and AgentShell becomes useful.
2. **One assistant:** `ai.json`, the `minosd.ai.*` methods, the built-in assistant in `minos-harness`; the launcher and Settings become clients; `agent.json` is migrated.
3. **Welcome:** component downloads and the four screens.
4. **Local models:** the `llama.cpp` runtime and the recommended-model table.
5. **Voice:** shared voice in `minosd`, multilingual Whisper, then LFM3-Audio after the measurements.
