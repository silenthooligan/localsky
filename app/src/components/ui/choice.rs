// What a form offers to choose from, when it is more than a few words.
//
// <Choice/> one out of a list: the browser's own list, one line tall whatever
//   it holds, with the keyboard and the phone's picker it brings along.
//   <SegmentedControl/> is for up to four short words that stand on one line.
// <Checks/> any number out of a list, in columns.
// <Days/> the days of the week, on one line at every width.

use leptos::prelude::*;

/// One line of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opt {
    /// The heading it stands under; lines of one group follow each other.
    /// Empty stands under none.
    pub group: &'static str,
    /// What is stored.
    pub value: String,
    /// What is read.
    pub label: String,
}

impl Opt {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            group: "",
            value: value.into(),
            label: label.into(),
        }
    }
    pub fn of(group: &'static str, value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            group,
            ..Self::new(value, label)
        }
    }
}

/// A list that never changes.
pub fn fixed(options: &[(&'static str, &'static str)]) -> Signal<Vec<Opt>> {
    Signal::stored(options.iter().map(|(v, l)| Opt::new(*v, *l)).collect())
}

/// The lines under their headings, in the order they came.
fn grouped(options: Vec<Opt>) -> Vec<(&'static str, Vec<Opt>)> {
    let mut groups: Vec<(&'static str, Vec<Opt>)> = Vec::new();
    for option in options {
        match groups.last_mut() {
            Some((group, rows)) if *group == option.group => rows.push(option),
            _ => groups.push((option.group, vec![option])),
        }
    }
    groups
}

/// The line for a stored value the list does not have. Without it the browser
/// shows the first line as chosen, and the next save would write that one.
fn unlisted(now: &str, options: &[Opt]) -> Option<String> {
    if options.iter().any(|o| o.value == now) {
        return None;
    }
    Some(if now.is_empty() {
        "Choose one".to_string()
    } else {
        format!("{now} (not in this list)")
    })
}

#[component]
pub fn Choice(
    value: RwSignal<String>,
    /// The lines. They may come later than the page: `fixed` for a list that
    /// never changes.
    #[prop(into)]
    options: Signal<Vec<Opt>>,
    /// The accessible name, where no `FormField` names the control.
    #[prop(into, optional)]
    name: String,
    #[prop(into, optional)] disabled: Signal<bool>,
    /// Fired when a person picks another line, never when the form fills it in.
    #[prop(optional)]
    on_change: Option<Callback<String>>,
) -> impl IntoView {
    let missing = Memo::new(move |_| options.with(|rows| unlisted(&value.get(), rows)));
    // `prop:selected` follows the value after a person has picked by hand;
    // `selected` is for the page before the program has loaded.
    let line = move |option: Opt| {
        let stored = option.value.clone();
        let chosen = move || value.with(|now| *now == stored);
        view! {
            <option value=option.value selected=chosen.clone() prop:selected=chosen>{option.label}</option>
        }
    };
    view! {
        <select
            class="ui-input"
            aria-label=(!name.is_empty()).then_some(name)
            disabled=move || disabled.get()
            on:change=move |ev| {
                let next = event_target_value(&ev);
                if value.get_untracked() != next {
                    value.set(next.clone());
                    if let Some(on_change) = on_change {
                        on_change.run(next);
                    }
                }
            }
        >
            {move || missing.get().map(|label| {
                line(Opt::new(value.get_untracked(), label))
            })}
            {move || grouped(options.get()).into_iter().map(|(group, rows)| {
                let rows = rows.into_iter().map(line).collect_view();
                if group.is_empty() {
                    rows.into_any()
                } else {
                    view! { <optgroup label=group>{rows}</optgroup> }.into_any()
                }
            }).collect_view()}
        </select>
    }
}

/// Take `what` out of the list, or put it in.
fn turn_over<T: PartialEq>(rows: &mut Vec<T>, what: T) {
    match rows.iter().position(|row| *row == what) {
        Some(at) => {
            rows.remove(at);
        }
        None => rows.push(what),
    }
}

#[component]
pub fn Checks(
    value: RwSignal<Vec<String>>,
    #[prop(into)] options: Signal<Vec<Opt>>,
    /// What the boxes together are about.
    #[prop(into)]
    name: String,
) -> impl IntoView {
    view! {
        <div class="checks" role="group" aria-label=name>
            {move || options.get().into_iter().map(|option| {
                let (key, stored) = (option.value.clone(), option.value);
                view! {
                    <label class="checks__item">
                        <input
                            type="checkbox"
                            prop:checked=move || value.with(|on| on.contains(&stored))
                            on:change=move |_| value.update(|on| turn_over(on, key.clone()))
                        />
                        <span>{option.label}</span>
                    </label>
                }
            }).collect_view()}
        </div>
    }
}

/// Sunday is 0, as the configuration counts them.
const DAYS: [(&str, &str); 7] = [
    ("Sun", "Sunday"),
    ("Mon", "Monday"),
    ("Tue", "Tuesday"),
    ("Wed", "Wednesday"),
    ("Thu", "Thursday"),
    ("Fri", "Friday"),
    ("Sat", "Saturday"),
];

/// "Sun" for 0. A day no week has gives a question mark.
pub fn day_short(day: u8) -> &'static str {
    DAYS.get(usize::from(day)).map_or("?", |(short, _)| short)
}

#[component]
pub fn Days(
    /// The chosen days, in the order of the week.
    value: RwSignal<Vec<u8>>,
    /// What the days are for.
    #[prop(into)]
    name: String,
) -> impl IntoView {
    view! {
        <div class="days" role="group" aria-label=name>
            {(0u8..).zip(DAYS).map(|(day, (short, full))| {
                let on = move || value.with(|days| days.contains(&day));
                view! {
                    <button
                        type="button"
                        class="days__day"
                        class:is-on=on
                        aria-pressed=move || on().to_string()
                        aria-label=full
                        on:click=move |_| value.update(|days| {
                            turn_over(days, day);
                            days.sort_unstable();
                        })
                    >
                        {short}
                    </button>
                }
            }).collect_view()}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_value_the_list_lacks_keeps_a_line_of_its_own() {
        let list = [Opt::new("loam", "Loam"), Opt::new("clay", "Clay")];
        assert_eq!(unlisted("clay", &list), None);
        assert_eq!(
            unlisted("peat", &list).as_deref(),
            Some("peat (not in this list)")
        );
        // Nothing chosen yet never reads as the first line.
        assert_eq!(unlisted("", &list).as_deref(), Some("Choose one"));
        assert_eq!(unlisted("", &[Opt::new("", "None")]), None);
        assert_eq!(unlisted("", &[]).as_deref(), Some("Choose one"));
    }

    #[test]
    fn lines_stand_under_their_headings_in_order() {
        let list = vec![
            Opt::of("Lawn", "a", "A"),
            Opt::of("Lawn", "b", "B"),
            Opt::of("Beds", "c", "C"),
            Opt::new("other", "Other"),
        ];
        let shape: Vec<(&str, usize)> = grouped(list).iter().map(|(g, r)| (*g, r.len())).collect();
        assert_eq!(shape, [("Lawn", 2), ("Beds", 1), ("", 1)]);
    }

    #[test]
    fn a_box_and_a_day_turn_over() {
        let mut days = vec![1u8, 3];
        turn_over(&mut days, 3);
        turn_over(&mut days, 0);
        assert_eq!(days, [1, 0]);
        assert_eq!(
            (day_short(0), day_short(6), day_short(7)),
            ("Sun", "Sat", "?")
        );
    }
}
