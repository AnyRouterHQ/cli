# anyr verification map

Read this before driving. Each file is a recipe: what the feature is, how a user reaches it, exact commands, what proves it.

## Baseline preconditions

- `scripts/up.sh <id>` done and `scripts/doctor.sh <run>` green. Never drive a run you did not start.
- Fake key and loopback mock gateway only. Terminal 110x34, `NO_COLOR=1`.
- Replace `<run>` below with the dir `up.sh` printed; `TX=scripts/tx.sh`.

## Proof and skip reporting

- Save the screen (`shot`) before and after each action, with the exit code and the agent record.
- Assert on text, never on position. Never assert a full key is absent by eye: grep for it.
- If a precondition is missing (agent not on PATH, mock lacks a route), the journey reports FAIL and the reason goes in that feature's Gotchas. Do not weaken it.

## Features

- [Home card](./home-card.md): the launcher screen: account, credits, selected agent, footer keys.
- [Launch an agent](./launch-agent.md): Enter hands off to the agent with the gateway URL, model and credential.
- [Signed-out home](./signed-out.md): no key yet: the sign-in prompt and what Enter does.
- [Script mode: exit codes and --json](./script-mode.md): no TTY: exit codes 0-8 and the JSON error envelope (delegated to the repo smoke).
