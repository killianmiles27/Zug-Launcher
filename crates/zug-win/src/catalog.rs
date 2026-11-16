//! Search catalog entries exposed by zug-win.
pub fn catalog() -> Vec<zug_search::SearchItem> {
    let mut items = crate::browser::catalog();
    items.extend(crate::dictation::catalog());
    items
}
