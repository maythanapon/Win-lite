//! Hands a tab to another window with its history, view, search and selection.

use crate::columns::Columns;
use crate::model::{GroupBy, Location, SortField, SortOrder, TabState, ViewMode};
use std::collections::HashSet;

/// A tab from another window. Its folder must be read again before `finish`.
pub struct MovedTab {
    pub tab: TabState,
    pub show_hidden: bool,
    selected: HashSet<String>,
    focused: Option<String>,
    anchor: Option<String>,
}

fn location(address: &str) -> Location {
    match address {
        "This PC" => Location::ThisPc,
        "Recycle Bin" => Location::RecycleBin,
        folder => Location::Dir(folder.to_string()),
    }
}

/// One `name=value` per line. Windows does not allow line breaks in paths.
pub fn to_text(tab: &TabState, show_hidden: bool) -> String {
    let path = |row: &usize| Some(tab.entries.get(*tab.filtered_indices.get(*row)?)?.path.clone());
    let mut lines = vec![
        ("at", tab.location.address_text()),
        ("hidden", show_hidden.to_string()),
        ("filter", tab.filter_text.replace(['\r', '\n'], " ")),
        ("view", tab.view_mode.as_str().to_string()),
        ("sort", tab.sort_field.as_str().to_string()),
        ("order", tab.sort_order.as_str().to_string()),
        ("group", tab.group_by.as_str().to_string()),
        ("columns", tab.columns.to_text()),
        ("scroll", tab.scroll_y.to_string()),
    ];
    lines.extend(tab.back_stack.iter().map(|l| ("back", l.address_text())));
    lines.extend(tab.forward_stack.iter().map(|l| ("forward", l.address_text())));
    lines.extend(tab.collapsed_groups.iter().map(|key| ("collapsed", key.clone())));
    lines.extend(tab.selected.iter().filter_map(path).map(|p| ("selected", p)));
    lines.extend(tab.focused_idx.as_ref().and_then(path).map(|p| ("focused", p)));
    lines.extend(tab.anchor_idx.as_ref().and_then(path).map(|p| ("anchor", p)));
    lines.into_iter().map(|(name, value)| format!("{name}={value}\n")).collect()
}

impl MovedTab {
    pub fn from_text(text: &str) -> Option<Self> {
        let mut lines = text.lines().filter_map(|line| line.split_once('='));
        let (_, address) = lines.next().filter(|(name, _)| *name == "at")?;
        let mut moved = Self {
            tab: TabState::new(location(address)),
            show_hidden: false,
            selected: HashSet::new(),
            focused: None,
            anchor: None,
        };
        let tab = &mut moved.tab;
        for (name, value) in lines {
            match name {
                "hidden" => moved.show_hidden = value == "true",
                "filter" => tab.filter_text = value.to_string(),
                "view" => tab.view_mode = ViewMode::parse(value),
                "sort" => tab.sort_field = SortField::parse(value),
                "order" => tab.sort_order = SortOrder::parse(value),
                "group" => tab.group_by = GroupBy::parse(value),
                "columns" => tab.columns = Columns::parse(value).unwrap_or_default(),
                "scroll" => tab.scroll_y = value.parse().unwrap_or(0),
                "back" => tab.back_stack.push(location(value)),
                "forward" => tab.forward_stack.push(location(value)),
                "collapsed" => drop(tab.collapsed_groups.insert(value.to_string())),
                "selected" => drop(moved.selected.insert(value.to_string())),
                "focused" => moved.focused = Some(value.to_string()),
                "anchor" => moved.anchor = Some(value.to_string()),
                _ => {}
            }
        }
        Some(moved)
    }

    /// Selects the same files again. Search results from subfolders are not there yet: the search
    /// starts over.
    pub fn finish(mut self) -> TabState {
        let tab = &mut self.tab;
        for (row, &i) in tab.filtered_indices.iter().enumerate() {
            let path = &tab.entries[i].path;
            if self.selected.contains(path) {
                tab.selected.insert(row);
            }
            if self.focused.as_ref() == Some(path) {
                tab.focused_idx = Some(row);
            }
            if self.anchor.as_ref() == Some(path) {
                tab.anchor_idx = Some(row);
            }
        }
        self.tab
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileEntry;
    use crate::nav::set_entries;

    fn files(names: &[&str]) -> Vec<FileEntry> {
        let file = |name: &&str| FileEntry {
            name: name.to_string(),
            name_lower: name.to_lowercase(),
            path: format!("C:\\a=b\\{name}"),
            is_dir: false,
            size: 0,
            modified_secs: 0,
            modified_str: String::new(),
            type_label: String::new(),
            extension: String::new(),
            is_hidden: false,
            found_in: None,
            cloud: None,
            taken: None,
        };
        names.iter().map(file).collect()
    }

    #[test]
    fn a_moved_tab_keeps_its_state() {
        let mut tab = TabState::new(Location::Dir("C:\\a=b".to_string()));
        tab.back_stack = vec![Location::ThisPc, Location::Dir("D:\\\u{0E23}\u{0E39}\u{0E1B}".to_string())];
        tab.forward_stack = vec![Location::RecycleBin];
        tab.view_mode = ViewMode::parse("list");
        tab.sort_order = SortOrder::Desc;
        tab.filter_text = "x".to_string();
        tab.scroll_y = 40;
        set_entries(&mut tab, files(&["x1", "x2", "x3", "other"]));
        tab.selected = HashSet::from([0, 2]);
        (tab.focused_idx, tab.anchor_idx) = (Some(2), Some(0));

        let mut moved = MovedTab::from_text(&to_text(&tab, true)).unwrap();
        assert!(moved.show_hidden);
        // A file came and another one went in the meantime.
        set_entries(&mut moved.tab, files(&["x0", "x1", "x3", "other"]));
        let now = moved.finish();
        let selected = |tab: &TabState| -> HashSet<String> {
            tab.selected.iter().map(|&row| tab.entries[tab.filtered_indices[row]].name.clone()).collect()
        };
        assert_eq!(selected(&now), selected(&tab));
        let row = |name: &str| now.filtered_indices.iter().position(|&i| now.entries[i].name == name);
        assert_eq!((now.focused_idx, now.anchor_idx), (row("x1"), row("x3")));
        assert_eq!((&now.location, &now.back_stack, &now.forward_stack), (&tab.location, &tab.back_stack, &tab.forward_stack));
        assert_eq!((now.view_mode, now.sort_order, now.scroll_y), (tab.view_mode, SortOrder::Desc, 40));
        assert_eq!(now.filter_text, "x");
    }

    #[test]
    fn text_that_is_not_a_tab_is_refused() {
        assert!(MovedTab::from_text("").is_none());
        assert!(MovedTab::from_text("C:\\Users").is_none());
    }
}
