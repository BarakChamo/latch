# Demo script

A 40-second recording for the README and launch posts. It shows one loop: the
agent breaks a rule, Latch reports it in the same turn, and the agent fixes it.

## Prepare

Install the Claude Code plugin, then create a small project.

```sh
mkdir latch-demo && cd latch-demo && git init
npm init -y && npm pkg set type=module scripts.lint="eslint ." && npm install --save-dev eslint
echo 'export default [{ rules: { "no-unused-vars": "error", eqeqeq: "error" } }];' > eslint.config.js
echo 'export const isAdult = (person) => person.age >= 18;' > people.js
echo 'node_modules/' > .gitignore
git add -A && git commit -m "Start"
```

Use a terminal about 100 columns wide with a large font. Hide other tabs and
anything private. Do one practice run, then `git restore . && rm -f latch.json`.

## Record

| Time | On screen | Caption |
| --- | --- | --- |
| 0–8 s | Run `npx latch-hooks config init`. Pause on the list it prints. | One command finds the checks you already have. |
| 8–12 s | Start `claude`. | |
| 12–25 s | Paste the prompt below. The edit lands and Latch's ESLint failure appears. | The agent breaks a rule. Latch tells it right away. |
| 25–35 s | Claude replaces `==` with `===`. No new report appears. | It fixes the problem in the same turn. Passing checks stay quiet. |
| 35–40 s | Show the README title and `github.com/BarakChamo/latch`. | Works with Claude Code, Codex, Copilot, and more. |

```text
Add this exact line to people.js, then handle any feedback you get:
export const isNamed = (person, name) => person.name == name;
```

The prompt asks for the mistake so that every take is the same. Say so in the
post, for example "I asked it to write a bug".

## Check the recording

- The failure names `eqeqeq` and `people.js`, and is readable at half size.
- `npm run lint` passes at the end.
- No usernames, tokens, or private paths are visible.
- The clip makes sense with the sound off.
