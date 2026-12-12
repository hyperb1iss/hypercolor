//! A keyboard highlight over a list that can change under it.
//!
//! The highlight belongs to the item it was put on and not to a place in the
//! list: another client can save a scene or take one off while the list is
//! open, and Enter must not run whatever moved to where the highlight was.
//! When its item is gone, the highlight falls to a neighbor the list names,
//! and the next Enter only settles it there.

/// Where the highlight sits among `items`: on its own item, or, once that is
/// gone, on the one `otherwise` names for it.
#[must_use]
pub fn highlighted_at<T: PartialEq>(
    highlighted: Option<&T>,
    items: &[T],
    otherwise: impl FnOnce(&T) -> Option<T>,
) -> Option<usize> {
    let highlighted = highlighted?;
    let at = |item: &T| items.iter().position(|other| other == item);
    at(highlighted).or_else(|| at(&otherwise(highlighted)?))
}

/// What Enter does with the highlight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Press<T> {
    Run(T),
    /// The item is gone. The highlight moves here and nothing runs: nobody
    /// has asked for this one.
    Moved(T),
    /// Nothing is highlighted.
    Nothing,
}

/// [`Press`] for the highlight among `items` as they are now.
#[must_use]
pub fn press<T: Clone + PartialEq>(
    highlighted: Option<&T>,
    items: &[T],
    otherwise: impl FnOnce(&T) -> Option<T>,
) -> Press<T> {
    match highlighted_at(highlighted, items, otherwise).map(|index| items[index].clone()) {
        Some(item) if Some(&item) == highlighted => Press::Run(item),
        Some(item) => Press::Moved(item),
        None => Press::Nothing,
    }
}
