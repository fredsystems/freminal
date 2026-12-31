---
title: Tabs and tab groups
description: Open, rearrange and rename tabs, collect them into named, coloured groups that you can collapse, and see how the tab bar looks under each style profile.
order: 25
---

Each window holds one or more tabs, and each tab holds one or more split panes. The tab bar shows
the tabs. By default it appears only when a window has more than one tab; set `show_single_tab`
under `[tabs]` in `config.toml` to show it all the time, and `position` to `"top"` or `"bottom"`
to choose which edge it sits on. See [the configuration reference](/docs/config/).

## Work with tabs

- **Open a tab:** click the `+` button at the end of the strip, choose **Tab** > **New Tab**, or
  press the `new_tab` key. The new tab goes at the end of the strip.
- **Open a tab with a preset:** choose **Tab** > **New Tab with Preset...**, or press the
  `new_tab_with_preset` key, and pick one from the list. See
  [presets](configuration.md#presets).
- **Switch tabs:** click a tab, choose **Tab** > **Next Tab** or **Previous Tab**, or use the
  keys in the table below.
- **Close a tab:** click the close button on the tab, or choose **Tab** > **Close Tab**. A
  window's last tab has no close button. If a command is still running in the tab, freminal asks
  before it closes; see `[close_guard]` in [the configuration reference](/docs/config/).
- **Rename a tab:** double-click it, or right-click it and choose **Rename Tab...**. A name you
  give a tab is kept; right-click and choose **Clear Custom Name** to go back to the title the
  shell sets.
- **Reorder tabs:** drag a tab along the strip and drop it where you want it, or use the
  `move_tab_left` and `move_tab_right` keys.
- **See every tab:** when the tabs do not all fit, the strip shows a run of them and a chevron
  button at the end. Click the chevron to open a list of all tabs, and choose one to switch to
  it.

These are the actions behind the tab keys, with the chords they have out of the box. An action
with no chord is bound by adding it under `[keybindings]` in `config.toml`; the full list and
how to write a chord are in [the keybindings reference](/docs/keybindings/).

| Action                       | Default chord                    |
| ---------------------------- | -------------------------------- |
| `new_tab`                    | `Ctrl+Shift+T`                   |
| `new_tab_with_preset`        | `Ctrl+Shift+Alt+T`               |
| `close_tab`                  | none                             |
| `next_tab`                   | `Ctrl+Tab`                       |
| `prev_tab`                   | `Ctrl+Shift+Tab`                 |
| `switch_to_tab_1` to `_9`    | `Ctrl+Shift+1` to `Ctrl+Shift+9` |
| `move_tab_left`              | none                             |
| `move_tab_right`             | none                             |
| `rename_tab`                 | none                             |
| `add_tab_to_new_group`       | none                             |
| `remove_tab_from_group`      | none                             |
| `toggle_tab_group_collapsed` | none                             |

On macOS, `Ctrl` in a chord stands for the Command key. `Ctrl+Shift+W` closes the focused pane,
and closes the tab when that is its last pane.

## Arrange split panes

You can move the focused pane around its tab without closing anything. What runs in it keeps
running, and it keeps the focus.

| Action                             | Default chord                  |
| ---------------------------------- | ------------------------------ |
| `move_pane_left`                   | `Ctrl+Shift+Alt+H`             |
| `move_pane_down`                   | `Ctrl+Shift+Alt+J`             |
| `move_pane_up`                     | `Ctrl+Shift+Alt+K`             |
| `move_pane_right`                  | `Ctrl+Shift+Alt+L`             |
| `stack_pane_with_neighbor`         | `Ctrl+Shift+Alt+S`             |

What a move does depends on what is next in that direction in the pane's own row or column:

- **One pane:** the two swap places. The sizes stay where they are, so moving back undoes it.
- **Several panes that share that place:** the pane moves in among them, next to the one level with
  it, and takes half of that one's space.
- **Nothing:** the pane leaves its row or column. With A above B in one column and nothing beside
  them, moving B right makes it a column of its own. With a single pane C to their right, B lands
  between A and C and takes half of C's space. If C's place is shared by several panes one above
  another, B moves in among them.

A pane that already fills a whole edge of the tab does not move further that way.

**Stack Pane with Neighbor** puts two panes that are side by side one above the other, or two that
are one above the other side by side. It takes the pane to the right or below, or the one before
it when there is none. To turn a row of four panes into a grid of two by two, stack the third pane
and then the first. A pane stacked onto a space that several panes already share takes half of that
space.

None of these does anything while a pane is zoomed.

### Pane title bars

While a tab shows more than one pane, each pane has a title bar across its top, so that you can tell
them apart. A lone pane has none, and neither does a zoomed one.

The bar shows the title that the shell or a program gave the pane. A pane without a title shows the
name of its folder, if the shell reports it, as it does with
[shell integration](shell-integration.md), and otherwise `Terminal`. A title made only of spaces or
invisible characters counts as no title. A program that sets no title,
such as `htop`, does not appear by name: the bar keeps showing what the shell last set, or the folder.

The focused pane's bar is in the theme's accent colour. While you type into several panes at once
with broadcast input, every bar is yellow. Click a bar to focus its pane.

A title bar takes one row from its pane, which is why you can turn it off. If you would rather have
the row, set `pane_title_bar` in `config.toml`, or change **Pane title bar** in the Settings window:

```toml
[tabs]
pane_title_bar = "never"
```

- `"split"`, the default, gives every pane of a split tab a bar, except a pane less than two
  rows high, which has no room for one.
- `"never"` gives no pane a bar.

See [the configuration reference](/docs/config/) for the other options.

## Group tabs

A tab group is a named, coloured set of neighbouring tabs. Use groups to keep related tabs
together, and collapse a group to get its tabs out of the way. Groups do not change what a tab
does or which panes it holds.

A group appears in the strip as a coloured **chip** just before its tabs, with a coloured line
below the chip and the group's tabs. The line runs along the tab bar's background, a small gap
under the tabs, and is one unbroken line across the whole group. A collapsed group has no line.
The chip shows the group's name, or only a coloured dot when the group has no name. A group's tabs
always sit side by side: freminal never lets another tab come between them.

### Create a group

Right-click a tab and choose **Add Tab to New Group**, or choose **Tab** > **Add Tab to New
Group**, or press the `add_tab_to_new_group` key. The tab becomes the only member of a new group
(the tab you right-clicked for the context menu, the active tab for the menu bar and the key), and
the group editor opens under its chip with the name field ready for typing. If the tab
was already in a group, it leaves that group first.

A new group is expanded and takes the colour that the window's other groups use least.

### Name and colour a group

Right-click the group's chip to open the group editor. It has:

- a name field. Type a name and press Enter, or click outside the editor, to keep it. Press
  Escape to put back the name the editor opened with. A name made only of spaces clears the name.
- eight colour swatches: red, green, yellow, blue, magenta, cyan, grey and orange. Click one to
  apply it at once; hover a swatch to see its name.
- the buttons **New Tab in Group**, **Ungroup** and **Close Group**, described below.

The colours follow your terminal theme. Red, green, yellow, blue, magenta, cyan and grey take the
theme's own colours, and orange is mixed from its red and yellow, so a group changes colour when
you change theme. A colour that would be hard to see against the tab bar is replaced by a clearer
one, and the text on a chip is chosen to stay readable. See [the themes reference](/docs/themes/)
for the themes themselves. You cannot pick an arbitrary colour.

### Add and remove tabs

- **Add a tab to a group:** right-click the tab, choose **Add Tab to Group** and pick a group.
  The submenu lists every other group with its colour and name (an unnamed group reads, for
  example, "Unnamed blue group"). The tab moves to the end of that group.
- **Remove a tab from its group:** right-click it and choose **Remove from Group**, or press the
  `remove_tab_from_group` key. A tab at either end of its group stays where it is. A tab from the
  middle moves to just after the group, so that the group stays in one piece.
- **Open a tab in a group:** choose **New Tab in Group** in the group editor. The new tab goes at
  the end of that group and becomes active.

A group with no tabs left disappears.

### Collapse and expand

Click a group's chip to collapse it. Its tabs are hidden and only the chip stays. Click the chip
again to expand it.

A collapsed chip also shows how many tabs the group holds, in a small pill in the chip's text
colour, followed by an attention mark when any of its tabs needs you. The mark is the most
urgent program-status badge among them (error, then blocked, then done, then working; see
[the kitty protocols page](kitty-protocols.md)), or the bell when none of them has a badge. A
hidden tab's event is therefore not missed.

The active tab is never inside a collapsed group:

- Collapsing the group that holds the active tab first switches to the nearest tab outside it,
  the one to its right or else the one to its left.
- If the group holds every tab in the window, there is no such tab, so it cannot be collapsed:
  clicking its chip does nothing.
- Switching to a tab in a collapsed group expands the group. That happens when you choose it in
  the overflow list, press `switch_to_tab_1` to `_9`, or add a tab to the group.

The `toggle_tab_group_collapsed` key, and **Tab** > **Collapse Tab's Group**, collapse the group
of the active tab. Because the active tab is always visible, they only collapse; to expand a
group, click its chip.

`next_tab` and `prev_tab` skip the tabs of collapsed groups. `switch_to_tab_1` to `_9` count
every tab in strip order, collapsed or not, so a number does not change when you collapse a
group.

### Dissolve or close a group

In the group editor:

- **Ungroup** dissolves the group. Its tabs stay where they are and become ordinary tabs.
- **Close Group** closes every tab in the group. If a command is running in any of them, freminal
  asks once for the whole group, and says how many tabs it will close. The button is not
  available when the group holds every tab in the window; close the window instead.

### Move tabs and groups by dragging

Drag a tab along the strip, and where you drop it decides its group:

- Dropped between two tabs of the same group, it joins that group.
- Dropped at the edge of its own group, it stays in it.
- Dropped at the edge of a different group, or between tabs that are not grouped, it leaves its
  group. Dropping next to a collapsed group's chip never puts the tab inside it.
- The gap right after another group's chip is not offered to a tab that is not in that group: the
  tab goes before the chip, outside the group, or further in, between the group's tabs.

While you drag, the coloured line under the tab shows the group it will be in if you drop it
there, and it has no line when it will be outside every group.

Drag a group's chip to move the whole group, with all of its tabs, as one block. It never lands
inside another group, and a drop that would split one goes to the nearer end of that group. An
expanded group can be picked up only while all of its tabs are shown in the strip; a collapsed one
can always be. Pressing a chip you cannot lift still collapses or expands it on release.

The `move_tab_left` and `move_tab_right` keys work the same way one step at a time. A tab at the
edge of its group first leaves the group without moving; a tab next to a group first joins it;
and a tab that is alone in its group jumps over a neighbouring group.

### Groups in the overflow list

When the tabs do not all fit, the chevron's list shows each group as a heading with its colour,
its name (or "Unnamed red group") and "(collapsed)" when it is collapsed, with the group's tabs
indented below it. The tabs that are not in a group follow. Tabs hidden in collapsed groups are
listed too; choosing one expands its group and switches to it. A window with no groups shows the
plain list.

### Groups and layouts

[Saved layouts](layouts.md#tab-groups-in-a-layout) keep each window's groups: their names,
colours, members and whether they are collapsed. A layout saved before groups existed loads as it
always did.

### Groups belong to a window

A group lives in one window. Each window has its own groups, and a layout stores them per
window.

## The tab bar's look

The look of the tab bar follows the `profile` option under `[chrome]` in `config.toml`, which
also styles the menus, dialogs and toasts. It can also be changed in the Settings window. See
[the configuration reference](/docs/config/).

```toml
[chrome]
profile = "modern"
```

- **`modern`**, the default, draws pill-shaped tabs. An idle tab has no fill and no border, a
  tab under the pointer gets a soft fill, and the active tab is a filled pill with rounded
  corners. Tabs sit a few points apart, and the bar is shorter than the `retro` bar. Both bars
  keep a little room under the tabs for the group line, whether or not there are groups. The
  close button shows only on the active tab and on the tab under the pointer; every other tab keeps
  the space free, so nothing shifts when the button appears. Text is in IBM Plex Sans, which comes
  with freminal.
- **`retro`** draws square tabs with outlines and dividers, and every tab shows its close
  button. Text is in your terminal font, and tabs are a little wider to hold as much of a title.

Group chips take the shape of the profile's tabs: rounded under `modern` and square under
`retro`.

Under both profiles, a background tab whose program rang the terminal bell keeps its usual colours
and text. A bell icon in the text colour and a thin warm underline along the tab's bottom edge mark
it, and both go away when you switch to the tab. On a tab in a group the underline stays inside
the tab, so it never touches the group's colour line, which is below the tab.
