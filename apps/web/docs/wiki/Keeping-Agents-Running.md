# Keeping Agents Running

Reverie exists for the hours you are not at the keyboard. This page covers how it notices an
agent has stopped and what it does when a usage limit or a failing process halts one.

A session that finishes its work just sits there, which is usually what you want. The
respawn controller that used to restart an idle session on a timer, with its presets and
its `/clear` cycle, has been retired along with the Ralph and orchestrator loops. Start
unattended work on a schedule with [Cron Jobs](Cron-Jobs) instead.

## How Reverie knows an agent is idle

Harder than it sounds, and worth understanding, because it is what every other feature here
is built on.

**For Claude sessions**, the naive signal does not work. Claude redraws its prompt marker
roughly once a second all the way through a turn, so "saw a prompt, waited two seconds,
called it idle" flipped working sessions to idle a couple of seconds into every turn. Its
real working indicator is an animated line whose glyph and wording both change, and terminal
repaints arrive in partial fragments, so matching it in the output stream does not work
either.

So Reverie waits for the pane to go quiet, then **asks the screen** what is on it before
believing the session is idle. Turn-start detection works the same way in reverse: a
sustained run of repaints marks a turn as started, with the same screen check vetoing mere
keystroke echo. Idle now lands a few seconds after a turn genuinely ends.

**For the other CLIs** it depends on what the CLI tells Reverie. Codex declares its own
prompt glyph and working line, so it gets the same screen check Claude does (before 1.26.1
every Codex session reported idle for its whole life). DeepSeek Harness reports idle,
working and blocked to Reverie itself, which is as precise as hooks. Everything else is
output stabilization: the session is idle when output stops changing. Coarser, and it is
why the features further down this page are Claude-only.

## Auto-resume when a usage limit resets

**Claude only.** At the top of **Session Options → Limits**, per session and off by default.

When Claude halts on a subscription limit, the message names the time the limit resets.
Reverie parses it, arms a timer for two minutes after that, then sends Escape followed by
`continue`.

Nothing else is sent to the session while it waits, so the conversation you are waiting to
resume is still there when the limit resets. This is the single most useful setting for
overnight runs on a subscription plan.

## The prompt cache readout

**Claude only.** On the Limits tab, below auto-resume.

Claude Code bills a turn against the cached conversation while that cache is warm, and lets the cache expire after a fixed idle time: one hour on a subscription within plan usage, five minutes on an API key, a cloud provider or extra-usage credits. The first turn after a longer break re-processes the whole context at the cache-write rate, which is why coming back to a big session after lunch costs more than the turns around it.

Claude Code 2.1.251 and newer reports the cache state on the statusline after every response, and Reverie's statusline exporter keeps it per session. The row shows **Warm until HH:MM** with the lifetime and the tokens that would be re-cached if it went cold, or **Cold** with the size of the re-cache the next turn pays. When Claude reports them it also shows the session's cache hit rate and the cause of the last cache miss (for example `ttl_expired_1h` or `tools_changed`), so a surprise miss has a reason next to it. If the conversation is compacted while it stays warm (Claude Code now does this on its own on large idle sessions, a manual `/compact` does it too, and so does a clearing of old tool results), the row notes **Context compacted at HH:MM** until the next turn: Claude Code reports no re-cache size until then. None of this raises an alert. The row refreshes live and flips to cold on its own when the lifetime passes, and the last state is kept across a Reverie restart so it is not blank until the session's next turn. Sessions without a statusline of their own also get a short `cache:until HH:MM` or `cache:cold` group in the terminal footer. The readout rides the plan usage chip's telemetry collection, which is on by default on desktop.

## The plan usage chip

**Claude only.** A header chip showing live subscription usage, on by default on desktop and
off on phones.

It works through a status line exporter that Reverie hands to `claude` as an ephemeral
setting when it spawns the session, never written to disk, which posts Claude's own rate
limit data back to Reverie. Your own status line (project-local, project, then
`~/.claude/settings.json`) is wrapped and printed through, and a `claude` you run by hand
outside Reverie sees nothing of it. Workspaces an older Reverie wrote the exporter into are
cleaned up the first time a session starts there. Codex limits come from a read-only poll of
its own app-server. Known limit: sessions inside a Docker case do not feed the chip yet.

The chip and the exporter are the same setting. Turning the chip on without the exporter
would leave it showing a dash forever, so resolve it in one place: **App Settings**. A
device writes the switch only when it flips the chip, so a phone (chip off by default)
saving its font size cannot switch collection off for your desktop.

## The PTY-exit breaker

The breaker trips when a session's process exits repeatedly and quickly, and blocks
automatic restarts so a broken configuration cannot spin forever.

It resets **only** on an explicit clear. Reattaching to the session does not clear it,
deliberately, so a UI reconnect cannot paper over a session that is genuinely failing to
start.

## A working overnight setup

1. Start a Claude session in the case you want worked on.
2. Give it a clear goal and let it start.
3. In **Session Options → Limits**, turn on **auto-resume on usage limit**.
4. Optionally turn on push notifications so a blocking question reaches your phone: see
   [Notifications And Approvals](Notifications-And-Approvals).

In the morning, the **Away Digest** summarizes what happened while you were gone, and the
run summary and lifecycle log carry the detail.

## Read next

- [Cron Jobs](Cron-Jobs) - starting work on a schedule instead of continuing it.
- [Notifications And Approvals](Notifications-And-Approvals) - being told when it needs you.
