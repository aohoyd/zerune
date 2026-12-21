//! Projects is a shortcut into the Recent list. Preserve the last Manual sort.
use super::{GroupBy, NavMode, NavigationSettings, RowDetails, SidebarSort};
use crate::row_layout::RowLayout;

impl NavigationSettings {
    pub fn projects(&self) -> bool {
        self.mode == NavMode::Projects || (self.recent_list() && self.group_by == GroupBy::Project)
    }

    pub fn project_layout(&self) -> Option<&RowLayout> {
        if self.projects() && self.row_details == RowDetails::Custom {
            self.row_layout.as_ref()
        } else {
            None
        }
    }

    pub fn select_group(&mut self, group: GroupBy) {
        self.mode = NavMode::Sessions;
        self.sidebar_sort = SidebarSort::Recent;
        self.group_by = group;
    }

    pub fn select_sort(&mut self, sort: SidebarSort) {
        if self.mode == NavMode::Projects {
            self.select_group(GroupBy::Project);
        }
        self.sidebar_sort = sort;
    }
}
