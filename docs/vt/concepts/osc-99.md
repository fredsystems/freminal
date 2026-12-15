# Desktop notifications (OSC 99)

OSC 99 is kitty's stateful desktop-notification protocol: a colon-separated
`key=value` metadata section followed by a payload, both reassembled across
chunked sequences. The wire format, its keys and its reply format are defined
by the [kitty desktop notifications
specification](https://sw.kovidgoyal.net/kitty/desktop-notifications/); this
page covers only what a user configures and the limits freminal applies on
top of it.

## Turning it on

Notifications are opt-in. In `config_example.toml`, the `[notifications]`
section needs:

- `enabled = true` — the master switch; nothing fires while it is off.
- `osc_99 = true` — the default once notifications are enabled.

Where the notification is shown is controlled by `routing_osc99` (`"toast"`,
`"system"`, `"both"`, `"system_when_unfocused"`, or `"disabled"`). With
notifications disabled, `osc_99 = false`, or `routing_osc99 = "disabled"`,
freminal does not speak OSC 99 at all: requests are ignored and a capability
query (`p=?`) goes unanswered, so a well-behaved application detects the
protocol as unsupported rather than getting a partial reply.

`osc99_filters` drops matching notifications before they are shown, by title,
body, application name or type, using a Rust regular expression per rule.

## What freminal supports

The in-window toast route supports the kitty 0.49.2 specification: identity
and update-in-place, focus and close actions, buttons, activation reports,
close tracking, expiry, standard icon names and the capability query. The
system route (the operating system's own notifications) depends on the
platform: see the limits below. The differences from kitty's own behavior —
mostly in platform limits and in exactly where text is cut when it is too long —
are listed in [freminal's kitty protocol
reference](https://github.com/fredsystems/freminal/blob/main/Documents/KITTY_PROTOCOL_REFERENCE.md),
under desktop notifications.

## Limits

A notification is capped at 1 MiB in total; title, body and each button
label at 64 KiB; an icon at 1 MiB; all notifications in flight together at
8 MiB, with the least recently touched ones evicted first. A title or body
is cut to 1024 characters and a button label to 256; control characters
other than newline are stripped first. On the system route, macOS and
Windows cannot report activation or close events, and have no buttons,
update-in-place or expiry. Those limits do not apply to the in-window toast
route, which supports buttons, activation reports, close tracking and expiry on
every platform. A capability query only advertises what the current platform
and routing can actually do.
