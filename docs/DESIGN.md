# LocalSky Design System (the spine)

The conventions every screen follows. P3-10 migrates the existing UI onto this spine
incrementally; the design-system gate (below) keeps drift from regrowing. This document is the source of truth a reviewer approves **once**, so the
per-component migration is mechanical, not 163 individual judgment calls.

## Product identity (0.9.4)

Use warm paper and dark ink in Light, deep green and soft white in Dark. DM Sans
is the interface family; Instrument Serif is reserved for page titles and the
daily watering headline. Words, labels, buttons and readings are DM Sans; monospace
is only for code and what a person copies: keys, tokens, configuration text. Labels and statuses are in normal case, never
capitals or spread letters. Keep the brand mark prominent, borders
clear, and shadows restrained. A colored edge or a tinted title marks a state,
such as a held day, a warning or the chosen item, never a section's identity:
every panel has the same plain title. A zone, source, sensor or controller is
named by its badge and icon. Theme preferences, Auto, high contrast, reduced
motion, and the radar's scientific scale remain.

Measurement colors have named tokens: `--chart-water` blue, `--chart-rain` teal,
`--chart-temperature` ochre, `--chart-soil` green, `--chart-pressure` violet and
`--chart-wind` slate. Put a visible key beside each multi-series chart, with its
units and line/bar shape. Trend-series hues remain stable. Threshold bars retain
teal before the reference line and use amber only for the excess; a reached
marker and "Threshold met" label distinguish the exact boundary. Rain beyond
the ET budget uses green after its marker. Never rely on color alone.
Label projections and retain missing data.
Decision colors are separate: watering blue, held amber, fault red, unknown gray;
confirmed completion and healthy equipment are green. Keep the reason in text
beside the state; a saved plan is not proof of completed watering.

## Primitives

Reach for a primitive before writing a raw element.

### `<Button>` (`components/ui/button.rs`)
Props: `variant` (a value or a signal), `size` (sm/md/lg), `icon`, `disabled`,
`loading`, `block`, `href` (renders an `<a>`), `on_click`, `aria_label`, children.

A screen shows one filled button, the thing the user came to do. When a form with
its own Save opens in the page, the page's button steps back to `secondary` until
the form closes. Actions repeated on every row are never filled. There is one
exception: while a restart is owed after a save, the restart notice shows its own
filled button on whatever page is open. An offer, such as the install prompt, is
never filled.

| variant | use for | examples |
|---|---|---|
| `primary` | the ONE main action of a view | Save, Run now, Quick Run, New rule |
| `secondary` | any other real action | Cancel (when it's a choice), Reset, Add another, Install, Apply on a suggestion |
| `ghost` | low-emphasis / tertiary / toolbar | Print, Download CSV, dismiss, "show more" |
| `danger` | destructive / irreversible | Delete, Remove, Revoke token |

There is no second filled variant. `success` (solid teal) had one user left, the
install prompt, and went when that button became `secondary`.

### `<Disclosure>` (`components/ui/disclosure.rs`)
Props: `label` (what is inside, in words), `meta` (one short fact beside it, such
as a count), `open` (a value or a signal), `row` (a row of columns in place of the
label), `quiet` (inside a panel: a line of text with its arrow, no box), `class`,
children. A `<details>`: a full-width row at least 44 px tall with
a chevron at the right end that turns, and the same hover and focus as the other
controls.

A closed section may hold an explanation, the evidence behind a decision, or one
day of a log. A setting, an action or a row somebody has to find goes on the page.
Never write a raw `<details>`. `app/tests/e2e/in-view.spec.ts` looks at every page
once, at rest on the demo's data, for both rules: it does not see what is behind a
click, what the demo has no data for, or a section hidden by other means. A settings card that opens (`SettingsCard`) has the same row and keeps
its actions outside the part that closes. The small "?" beside a title
(`HelpHint`) is a tooltip, not a section.

### `<SaveBar>` (`components/ui/save_bar.rs`)
Props: `visible` (the form has unsaved changes), `saving`, `edits` (a count that
goes up with every change), `problem` (what the last save did not store, and why;
clear it when the form changes), `behind` (the settings were changed somewhere else:
the filled button reads "Load the current settings", and `on_save` does that), `on_save`,
`on_discard`. For every settings form that
saves: Discard and Save changes stay at the bottom of the window, above the phone's tab
bar, while something is unsaved, and leave the page the rest of the time. Its Save
is the one filled button, so any other steps back to `secondary` while it shows.
Put it last in `.settings-page`, outside a fieldset that is disabled while saving.
It is sticky, so it never covers the end of the form. When it appears it brings
the field being edited above it; when it leaves, the keyboard focus goes to the
control edited last, or to the page's heading. One page has one bar, also when it
saves in more than one request: `problem` then names the part. `FormDraft`
(`components/settings/page.rs`) holds the form beside what is stored and drives the
bar; a save says how it went in a toast. It saves only what was changed on the page, in
the settings as they are by then; when somebody else changed the same thing, nothing is
saved and nothing typed is dropped. "Load the current settings" then shows the current
values with only what was typed here on top. A form whose settings leave out what is not
complete, such as a channel without its address, gives `FormDraft::whole` for that.
Radar still has its own Save at the end.

### `<SettingsPage>` (`components/settings/page.rs`)
Props: `title`, `help` (the topic of the "?" beside the title), `intro` (one
sentence), `editing` (an editor with its own title fills the page), children. The
frame of every page under Settings, on its own route and in the pane: one width
(`--settings-pane-max`), one left edge, one gap between panels. A panel stands on the
page, never in another panel; what repeats inside it is a row with a hairline
(`.settings-rows`, `.device-list__rows`). A field has a hint only when it says
something the label does not. The page's one filled button sits at the top right of
its first panel, or in the SaveBar.

### The card surface (`@include surface`, `app/style/_mixins.scss`)
The grouped-content surface: `elev-1` fill, hairline border, `radius-lg`, one
restrained shadow, and no colored stripe. Use the mixin instead of a bespoke
card-like rule; keep genuinely one-off surfaces (the emergency Stop-All panel)
bespoke.

### The chosen option (`@include selected`, `app/style/_mixins.scss`)
One look for whatever is chosen in a segmented control, a range picker, a tile or
a view switch: a tint, an outline and bold type. Never a solid fill, which belongs
to the main action, and never color alone.

### Choices in a form (`ui/choice.rs`, `ui/number_input.rs`, `ui/form_part.rs`)
Which control a question gets depends on how many answers it has, never on taste:

- up to four short words that stand on one line at 390 px: `<SegmentedControl>`;
- one out of a longer list, or out of a list somebody else fills (zones, stations,
  plants): `<Choice>`, the browser's own list, with group headings where they help;
- any number out of a list: `<Checks>`; the days of the week: `<Days>`;
- on or off: `<Toggle>`;
- a number: `<NumberInput>` with the `Dimension` it is measured in. It is typed and
  read in the viewer's unit and leaves alone what is being typed.

A form is flat. Fields that belong together stand in a `<FormPart>`: a hairline and a
heading, no box. Several things of one kind (the readings of a device, the probes of a
zone) are `<FormRow>`s in it: each with its name and Remove, a hairline between two of
them. The name of a thing comes first; its id is made from the name and is
shown nowhere but in Nerd mode. What a setting does as it stands goes under its field
as `.form-effect`, with numbers from the engine's own tables.

A form ends in `<FormActions>`: its buttons, and above them what stopped the last save. In
a side panel the row stays in view, so the reason is seen from anywhere in the form.

## What to migrate vs leave specialized

**Migrate** to `<Button>`: generic primary/secondary/ghost/danger actions, the bulk
of settings Save/Reset/Add/Delete, dialog confirm/cancel, toolbar actions.

**Leave specialized** (a generic button would regress the design or the affordance):
- **Segmented / toggle groups** (override Auto/Skip/Run, verdict toggles). These are
  radio-like controls, not buttons.
- **Preset chips** (rain-delay 24h/48h/72h). (Candidate for a future `<ChipGroup>`.)
- **Emergency Stop-All**: safety-critical and intentionally distinctive; keep its
  prominent bespoke style rather than flatten it into a standard `danger` button.
- **Icon-only affordances**: the `×` close on prompts/sheets (already conventionalized
  per surface).

When in doubt: if it's a standalone "do this thing" action, it's a `<Button>`; if it's
part of a custom control (a group, a chip rail, a slider), it stays.

## One part for each job

- **A number being measured now** that changes while you look at it is a
  `StatTile`: wind, soil moisture, rain today.
- **Everything else with a name and a value** (a count, a plan, a setting, the
  total of a past period) is a `Fact` in a `<dl class="facts">`. Add
  `facts--columns` where several short ones are seen at once, and put the list
  in a `facts-room` with `facts-across` where it should be one row on a wide
  panel: the pairs then stand close together and no fact is left alone.
- **Switching between views of the same thing** is a `ViewSwitch`, the
  `SegmentedControl` for a choice the address keeps. A row of links to other
  pages is navigation and is not one.
- **Nothing here yet**: `EmptyState` when one action on another page fixes it
  and no filled button stands beside it, otherwise one plain sentence in
  `<p class="empty-note">` that says what is missing and what comes next.
- **A pill is a state**: on, off, not reachable, wet, skipped. What kind of
  thing something is, or how many there are, is plain text (`plain-kind`).

## Values and descriptions

Temperature callouts use `TemperatureValue`: a prominent number, raised degree
glyph and smaller, readable F/C scale, kept on one line. It follows the viewer's
unit preference and supplies a full spoken value. `StatTile` accepts
`temperature_f` for this anatomy; do not concatenate a bare `F` onto a number.
Compact forecast rows and chart axes may retain their existing short notation.

Weather outlook cards explain the forecast signal before showing model values.
CAPE and pressure readings belong in expandable Forecast details. Gusts or
falling pressure alone do not earn a thunderstorm title. Label forecast peak
windows explicitly and keep unreported readings absent.

Keep each value together, including its unit. Do not split identifiers across
lines, clip values, or replace them with an ellipsis. Let the description wrap
and the row grow before taking space away from the value. When a table cannot
fit intact values, allow horizontal scrolling within the table, including by
keyboard. Apply this rule to the app and documentation at every screen size.

## Text sizes, corners, shadows

Each has a short list of names in `app/style/_tokens.scss`, and nothing else is used. A
text is sized by what it is, not by the room it stands in, and a size has one name.
Where a small text fits two names, take the larger one if the row has room.

| text | value | for |
|---|---|---|
| `--text-display` | 2.75 to 4.5rem | the one number a page opens with, such as the temperature |
| `--text-h1` | 2 to 2.75rem | the title of a page, and the number of a card that has only one |
| `--text-stat` | 1.4 to 1.9rem | a reading on a tile |
| `--text-h2` | 1.3rem | the title of a panel or a sheet |
| `--text-h3` | 1.1rem | a title inside a panel; the figures of a row |
| `--text-body` | 1rem | reading text, the label of a field, what is typed |
| `--text-body-sm` | 0.92rem | helper texts, dense lists |
| `--text-meta` | 0.78rem | labels beside a value, notes, times, dense tables |
| `--text-micro` | 0.68rem | what stands in a chip or under an icon |

Corners: `--radius-sm` for what stands inside a control, a row or a small button,
`--radius-md` and `--radius` for tiles, cards and groups, `--radius-lg` for panels and
sheets. A visual style gives them other values. A pill (`999px`) and a circle (`50%`)
are shapes and are written as they are.

Shadows say how high something lies: `--shadow-1` a panel, `--shadow-2` a bar, a menu
or a card under the pointer, `--shadow-3` what lies over the page. The rings are names
too: `--hover-ring`, `--press-ring`, `--focus-halo`, and `--chosen-edge` for the row
that is open beside its list. A glow never decorates: it says that water runs, on
the card of the zone and around the emergency stop.

A value of its own stands beside its reason, in the comment right above the rule:

```scss
// off-scale: a unit keeps its share of the number it follows, whatever size that has.
font-size: 0.75em;
```

## Every part on one page

`/parts` shows every part of `components/ui/` in its states, and the icons
(`components/parts.rs`). It is in no menu. The demo and a development build have it; an
ordinary installation answers "Page not found". A new part, or a new state of one, goes
there: two tests fail for a part or an icon that is missing. `smoke.spec.ts`
photographs the page in Dark and Light at phone and desktop width, and again with a
side panel, a question asked from inside it, a question of its own, the save bar, and
the notices above that bar.

## Spacing

Use the `--space-0 … --space-9` scale. No bare `px`/`rem` for spacing. Allowed bare
values: hairlines (`1px`/`2px` borders, dividers), `0`, and `1px`-class visual details.

## Breakpoints: 3 tiers

Collapse the scattered `max-width` values (600/560/540/720/860/920/980/1024/1440…) onto
three layout tiers. Orthogonal queries (`prefers-reduced-motion`, `prefers-color-scheme`,
`prefers-contrast`/`forced-colors`, `print`) are NOT tiers and stay as-is.

| tier | query | layout |
|---|---|---|
| phone | `(max-width: 760px)` | single column; bottom tab-bar nav; sidebar hidden |
| tablet | `(min-width: 761px) and (max-width: 1100px)` | 64px icon rail sidebar |
| desktop | `(min-width: 1101px)` | full sidebar + content |

## Z-index

One named ladder (`--z-*`); never hardcode a raw z-index. Higher tier always wins.
A page scrolls under the frame around it, so whatever a page raises stands below
`--z-nav`, its open help included.

| token | value | layer |
|---|---|---|
| `--z-base` | 1 | in-flow raised bits (active cells, chips) |
| `--z-raised` | 10 | a panel whose help is open, a chart's readout, the save bar |
| `--z-dropdown` | 100 | popovers, menus, tooltips, help texts |
| `--z-nav` | 150 | the frame: sidebar, app bar, bottom tab-bar, the running strip |
| `--z-backdrop` | 200 | modal/sheet scrims |
| `--z-modal` | 300 | sheets, dialogs |
| `--z-toast` | 400 | toasts / notifications |

Where notices would lie on the save bar they come up above it, so Save and Discard stay
in reach. A question asked from inside a side panel or a form lies over the whole
window, like any other: an open panel keeps no `transform`, not even one that moves
nothing, because it would become the frame of the question.

(New code uses these now; the existing scattered raw z-indexes are retrofitted in a
separate visually-verified pass so stacking order isn't disturbed blind.)

## Viewport height

Use `100dvh` (with a `100vh` fallback line before it) for full-viewport heights so
mobile browser chrome doesn't clip the layout.

## The design-system gate

A script, `design_system.py`, runs before the compile on every pull request, check branch
and merge, and on any PC in a second. It fails on:

- a text size, a corner radius or a shadow in `style/`, `src/`, `crates/` or `app/public/*.js`
  that is not a name of the scale. It names the file, the line and the names to choose from;
- the same where a program sets it: `set_property("font-size", …)`, `.style.fontSize = …`;
- a name of the scale that is set outside the scale, the themes and the visual styles,
  and a text size that two names have;
- `var(--name)` where nothing gives that name a value, for any property. The browser drops
  such a rule without a word. With a fallback, `var(--name, 50%)`, the name may be missing;
- an `off-scale:` without a reason, or beside a rule that needs none. The others are
  counted and printed with their reasons on every run;
- `btn-clay`, the retired button family. A comment may name it.

It also prints how many raw `<button>` there are. Those left have a shape of their own (rows,
tiles, theme cards, arrows); a plain button is `<Button>`. It does not read
`app/public/offline.html`, which is shown when no stylesheet can be loaded.

## Migration status

Incremental, one surface per slice, each visually verified.

Done: `100vh → 100dvh`; the spine (styled Card, z-scale, Button
`class` prop); ~79 settings + wizard + form buttons → `<Button>`; **`.btn-clay*` fully
deleted**; the install CTA → `secondary`; the design-system gate; every text size,
corner radius and shadow from the scale.

Remaining: bespoke-class surfaces (login, page header, radar, the irrigation controls'
own specialized buttons), the breakpoint consolidation (11 → 3 tiers), the z-index
retrofit onto `--z-*`, and the ~35 hardcoded colors → tokens.
