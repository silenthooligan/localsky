# LocalSky Design System (the spine)

The conventions every screen follows. P3-10 migrates the existing UI onto this spine
incrementally; a CI grep gate (below) keeps drift from regrowing once the migration
is clean. This document is the source of truth a reviewer approves **once**, so the
per-component migration is mechanical, not 163 individual judgment calls.

## Product identity (0.9.4)

Use warm paper and dark ink in Light, deep green and soft white in Dark. DM Sans
is the interface family; Instrument Serif is reserved for page titles and the
daily watering headline. Words, titles, labels and buttons are DM Sans; monospace
is for figures, times and identifiers. Keep the brand mark prominent, borders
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
label), `class`, children. A `<details>`: a full-width row at least 44 px tall with
a chevron at the right end that turns, and the same hover and focus as the other
controls.

A closed section may hold an explanation, the evidence behind a decision, or one
day of a log. A setting, an action or a row somebody has to find goes on the page.
Never write a raw `<details>`. `tests/e2e/in-view.spec.ts` looks at every page
once, at rest on the demo's data, for both rules: it does not see what is behind a
click, what the demo has no data for, or a section hidden by other means. A settings card that opens (`SettingsCard`) has the same row and keeps
its actions outside the part that closes. The small "?" beside a title
(`HelpHint`) is a tooltip, not a section.

### `<SaveBar>` (`components/ui/save_bar.rs`)
Props: `visible` (the form has unsaved changes), `saving`, `edits` (a count that
goes up with every change), `problem` (what the last save did not store, and why;
clear it when the form changes), `on_save`, `on_discard`. For every settings form that
saves: Discard and Save changes stay at the bottom of the window, above the phone's tab
bar, while something is unsaved, and leave the page the rest of the time. Its Save
is the one filled button, so any other steps back to `secondary` while it shows.
Put it last in `.settings-page`, outside a fieldset that is disabled while saving.
It is sticky, so it never covers the end of the form. When it appears it brings
the field being edited above it; when it leaves, the keyboard focus goes to the
control edited last, or to the page's heading. One page has one bar, also when it
saves in more than one request: `problem` then names the part. `FormDraft`
(`components/settings/page.rs`) holds the form beside what is stored and drives the
bar; a save says how it went in a toast. Radar still has its own Save at the end.

### `<SettingsPage>` (`components/settings/page.rs`)
Props: `title`, `help` (the topic of the "?" beside the title), `intro` (one
sentence), `editing` (an editor with its own title fills the page), children. The
frame of every page under Settings, on its own route and in the pane: one width
(`--settings-pane-max`), one left edge, one gap between panels. A panel stands on the
page, never in another panel; what repeats inside it is a row with a hairline
(`.settings-rows`, `.device-list__rows`). A field has a hint only when it says
something the label does not. The page's one filled button sits at the top right of
its first panel, or in the SaveBar.

### The card surface (`@include surface`, `style/_mixins.scss`)
The grouped-content surface: `elev-1` fill, hairline border, `radius-lg`, one
restrained shadow, and no colored stripe. Use the mixin instead of a bespoke
card-like rule; keep genuinely one-off surfaces (the emergency Stop-All panel)
bespoke.

### The chosen option (`@include selected`, `style/_mixins.scss`)
One look for whatever is chosen in a segmented control, a range picker, a tile or
a view switch: a tint, an outline and bold type. Never a solid fill, which belongs
to the main action, and never color alone.

## What to migrate vs leave specialized

**Migrate** to `<Button>`: generic primary/secondary/ghost/danger actions, the bulk
of settings Save/Reset/Add/Delete, dialog confirm/cancel, toolbar actions.

**Leave specialized** (a generic button would regress the design or the affordance):
- **Segmented / toggle groups** (override Auto/Skip/Run, verdict toggles). These are
  radio-like controls, not buttons. (Candidate for a future `<SegmentedControl>`.)
- **Preset chips** (rain-delay 24h/48h/72h). (Candidate for a future `<ChipGroup>`.)
- **Emergency Stop-All**: safety-critical and intentionally distinctive; keep its
  prominent bespoke style rather than flatten it into a standard `danger` button.
- **Icon-only affordances**: the `×` close on prompts/sheets (already conventionalized
  per surface).

When in doubt: if it's a standalone "do this thing" action, it's a `<Button>`; if it's
part of a custom control (a group, a chip rail, a slider), it stays.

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

| token | value | layer |
|---|---|---|
| `--z-base` | 1 | in-flow raised bits (active cells, chips) |
| `--z-raised` | 10 | sticky headers / mobile app bar |
| `--z-nav` | 20 | bottom tab-bar |
| `--z-dropdown` | 100 | popovers, menus, tooltips |
| `--z-backdrop` | 200 | modal/sheet scrims |
| `--z-modal` | 300 | sheets, dialogs |
| `--z-toast` | 400 | toasts / notifications |

(New code uses these now; the existing scattered raw z-indexes are retrofitted in a
separate visually-verified pass so stacking order isn't disturbed blind.)

## Viewport height

Use `100dvh` (with a `100vh` fallback line before it) for full-viewport heights so
mobile browser chrome doesn't clip the layout.

## CI grep gate (live, the CI quality-gate job)

- **HARD FAIL**: any `btn-clay` in `src/` or `style/` (the legacy family is retired;
  comments exempt). Prevents regrowth.
- **Informational** (warn): the raw `<button>` count still migrating onto `<Button>`.
  Flips to hard-fail when it reaches ~0 (then a bare `px`/`rem` SCSS check joins it).

## Migration status

Incremental, one surface per slice, each visually verified.

Done: `100vh → 100dvh`; the spine (styled Card, z-scale, Button
`class` prop); ~79 settings + wizard + form buttons → `<Button>`; **`.btn-clay*` fully
deleted**; the install CTA → `secondary`; the CI hard-fail gate.

Remaining: bespoke-class surfaces (login, page header, radar, the irrigation controls'
own specialized buttons), the breakpoint consolidation (11 → 3 tiers), the z-index
retrofit onto `--z-*`, and the ~35 hardcoded colors → tokens.
