// Design-system primitives. Each wraps an SCSS class in main.scss; theme
// tokens drive every color so [data-theme="..."] switching applies
// automatically.
//
// Shipped:
//   icon.rs       - single app-wide inline-SVG registry (currentColor)
//   button.rs     - primary/secondary/ghost/danger button, sizes, loading
//   disclosure.rs - the one section that opens: a row, its chevron, the body
//   save_bar.rs   - Save and Discard, pinned while a form has unsaved changes
//   panel.rs      - container with optional title + badge
//   sheet.rs      - viewport-aware bottom-sheet (mobile) / centered modal
//   toggle.rs     - iOS-style switch with label + helptext
//   slider.rs     - range + value chip with suffix
//   stepper.rs    - +/- integer-ish spinner
//   segmented.rs  - up to four short choices on one line (radiogroup)
//   choice.rs     - a list to choose from: one line, several, or weekdays
//   number_input.rs - a number, stored in one unit and typed in the viewer's
//   form_part.rs  - the fields that belong together, under a heading
//   form_actions.rs - the buttons that end a form, and what stopped a save
//   form_row.rs   - one of several alike things in such a part
//   form_field.rs - label + helptext + error wrapper
//   empty_state.rs - icon + title + body + CTA for empty pages
//   skeleton.rs   - shimmering ghost placeholders for first-load states
//   stat_tile.rs  - label + big number + delta + inline sparkline
//   sparkline.rs  - inline single-series SVG trend line
//   line_chart.rs - multi-series SVG chart (paths) + HTML legend/axes
//   link_row.rs   - a row that leads somewhere: icon, name, one line, a mark
//   toast.rs      - ToastHub context + ToastViewport stack
//   help_hint.rs  - tooltip/popover wrapper
//   photo_field.rs - file upload + preview
//   secret_input.rs - masked input + show/hide reveal toggle
//   transition.rs - one change shown as a move from the old page to the new

pub mod button;
pub mod chart_key;
pub mod choice;
pub mod confirm_sheet;
pub mod diagnostic_details;
pub mod disclosure;
pub mod empty_state;
pub mod facts;
pub mod field_labels;
pub mod form_actions;
pub mod form_field;
pub mod form_part;
pub mod form_row;
pub mod help_hint;
pub mod icon;
pub mod line_chart;
pub mod link_row;
pub mod number_input;
pub mod page_head;
pub mod panel;
pub mod photo_field;
pub mod save_bar;
pub mod secret_input;
pub mod segmented;
pub mod sheet;
pub mod skeleton;
pub mod slider;
pub mod sparkline;
pub mod stat_tile;
pub mod stepper;
pub mod temperature_value;
pub mod toast;
pub mod toggle;
pub mod transition;

pub use button::Button;
pub use chart_key::ChartKey;
pub use choice::{day_short, fixed, Checks, Choice, Days, Opt};
pub use confirm_sheet::ConfirmSheet;
pub use disclosure::Disclosure;
pub use empty_state::EmptyState;
pub use facts::Fact;
pub use form_actions::FormActions;
pub use form_field::FormField;
pub use form_part::FormPart;
pub use form_row::FormRow;
pub use help_hint::HelpHint;
pub use icon::Icon;
pub use line_chart::{LineChart, Series};
pub use link_row::LinkRow;
pub use number_input::{number_text, text_number, NumberInput};
pub use page_head::{tab_title, LiveTab, PageHead};
pub use panel::Panel;
pub use photo_field::PhotoField;
pub use save_bar::SaveBar;
pub use secret_input::{ByHand, SecretInput};
pub use segmented::{SegmentedControl, ViewSwitch};
pub use sheet::{Sheet, SheetVariant};
pub use skeleton::{Skeleton, SkeletonRows};
pub use slider::Slider;
pub use sparkline::Sparkline;
pub use stat_tile::StatTile;
pub use stepper::Stepper;
pub use temperature_value::TemperatureValue;
pub use toast::{use_toast, ToastHub, ToastKind, ToastViewport};
pub use toggle::{Switch, Toggle};
pub use transition::{row_style, with_move, Move};

pub use diagnostic_details::DiagnosticDetails;
