//! What a world's hooks are told of one call: that it begins, once, and that it ends, once.

use std::{borrow::ToOwned, format, string::String, vec::Vec};

use super::{Breach, Step};

/// Checks that every labelled call in `steps` was told once, and answers their entries, in order.
///
/// Each is entered once and left once, as itself, with nothing told in between: a call made of
/// others is one call, and a wait that tries again is one wait.
///
/// A resource's release is no call, and may be told inside one: a call that gives up a descriptor
/// it opened drops it there. A release is told under its type's name (`LibcFd::drop`), which holds
/// no `.` as every call's entry does.
///
/// `steps` is what one thread was told, by an observer that let every call run
/// ([`ObservedRun::run`](super::ObservedRun::run) with no answers). A call made without a label is
/// not checked.
///
/// ```
/// use worldports::conformance::{Step, told_once};
///
/// let site = Step::EnteredSite { site: "quotes.save".to_owned(), entry: "fs.write".to_owned() };
/// // A part that made the call and told nobody:
/// let breach = told_once(&[site, Step::LeftSite]).unwrap_err();
/// assert_eq!(breach.to_string(), "told_once: `Kernel::enter` was told nothing of `fs.write`");
/// ```
///
/// # Errors
/// The first call told in any other way.
pub fn told_once(steps: &[Step]) -> Result<Vec<String>, Breach> {
    let mut checked = Vec::new();
    let mut steps = steps.iter();
    while let Some(step) = steps.next() {
        let Step::EnteredSite { entry: labelled, .. } = step else { continue };
        let told: Vec<&Step> = steps.by_ref().take_while(|s| !matches!(s, Step::LeftSite)).filter(|s| !is_release(s)).collect();
        let once = match told[..] {
            [Step::Entered { entry: entered, .. }, Step::Left { entry: left, .. } | Step::Unwound { entry: left }] => entered == labelled && left == labelled,
            _ => false,
        };
        if !once {
            let what = if told.is_empty() {
                format!("was told nothing of `{labelled}`")
            } else {
                format!("was told {told:?} of one call of `{labelled}`")
            };
            return Err(Breach::Answer {
                case: "told_once",
                call: "Kernel::enter",
                what,
            });
        }
        checked.push(labelled.to_owned());
    }
    Ok(checked)
}

/// Whether `step` tells of a resource's release: its entry is a type's name, not `part.call`.
fn is_release(step: &Step) -> bool {
    match step {
        Step::Entered { entry, .. } | Step::Left { entry, .. } | Step::Unwound { entry } | Step::NotMade { entry } => !entry.contains('.'),
        _ => false,
    }
}
