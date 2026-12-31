//! Which columns the Details view shows after the name, and how wide each is.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Modified,
    Taken,
    Type,
    Size,
}

impl Column {
    /// In screen order.
    pub const ALL: [Column; 4] = [Column::Modified, Column::Taken, Column::Type, Column::Size];
}

const DEFAULT_WIDTHS: [u16; 4] = [136, 136, 142, 78];
const MIN_WIDTH: u16 = 48;
const MAX_WIDTH: u16 = 2000;
const MIN_NAME_WIDTH: f32 = 110.0;

/// Widths in pixels at 100% scale, in the order of `Column::ALL`. 0 is hidden. The name gets
/// the rest of the room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Columns([u16; 4]);

impl Default for Columns {
    fn default() -> Self {
        Self(DEFAULT_WIDTHS).toggled(Column::Taken)
    }
}

impl Columns {
    pub fn width(self, column: Column) -> u16 {
        self.0[column as usize]
    }

    pub fn shows(self, column: Column) -> bool {
        self.width(column) > 0
    }

    pub fn total(self) -> f32 {
        self.0.iter().map(|&w| f32::from(w)).sum()
    }

    pub fn toggled(mut self, column: Column) -> Self {
        let i = column as usize;
        self.0[i] = if self.0[i] > 0 { 0 } else { DEFAULT_WIDTHS[i] };
        self
    }

    /// Leaves out columns until the name has room.
    pub fn fit(mut self, room: f32) -> Self {
        for column in [Column::Type, Column::Taken, Column::Size, Column::Modified] {
            if room - self.total() >= MIN_NAME_WIDTH {
                break;
            }
            self.0[column as usize] = 0;
        }
        self
    }

    /// The columns after the left edge of `column` moved `by` to the left. The column before it
    /// gives or takes the room, so the other edges stay where they are.
    pub fn with_edge_moved(mut self, column: Column, by: f32, room: f32) -> Self {
        let shown = self.fit(room);
        if !shown.shows(column) {
            return self;
        }
        let spare = |c: Column| f32::from(shown.width(c).saturating_sub(MIN_WIDTH));
        let before = Column::ALL[..column as usize].iter().rev().find(|c| shown.shows(**c));
        let room_before = match before {
            Some(&c) => spare(c),
            None => (room - shown.total() - MIN_NAME_WIDTH).max(0.0),
        };
        let by = by.clamp(-spare(column), room_before).round() as i16;
        self.0[column as usize] = self.width(column).saturating_add_signed(by);
        if let Some(&c) = before {
            self.0[c as usize] = self.width(c).saturating_add_signed(-by);
        }
        self
    }

    pub fn to_text(self) -> String {
        self.0.map(|w| w.to_string()).join(",")
    }

    pub fn parse(text: &str) -> Option<Self> {
        let widths: Vec<u16> = text.split(',').map(|w| w.parse().ok()).collect::<Option<_>>()?;
        let valid = widths.iter().all(|w| *w == 0 || (MIN_WIDTH..=MAX_WIDTH).contains(w));
        valid.then_some(Self(widths.try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_pane_leaves_out_columns_but_remembers_them() {
        let all = Columns::default().toggled(Column::Taken);
        assert_eq!(all.fit(1000.0), all);
        assert_eq!(all.fit(550.0), Columns([136, 136, 0, 78]));
        assert_eq!(all.fit(400.0), Columns([136, 0, 0, 78]));
        assert_eq!(all.fit(100.0), Columns([0, 0, 0, 0]));
    }

    #[test]
    fn moving_an_edge_resizes_only_the_columns_beside_it() {
        let columns = Columns([136, 0, 142, 78]);
        // The first edge is shared with the name.
        assert_eq!(columns.with_edge_moved(Column::Modified, 20.0, 800.0), Columns([156, 0, 142, 78]));
        // Hidden columns are skipped.
        assert_eq!(columns.with_edge_moved(Column::Type, 30.0, 800.0), Columns([106, 0, 172, 78]));
        assert_eq!(columns.with_edge_moved(Column::Size, -20.0, 800.0), Columns([136, 0, 162, 58]));
    }

    #[test]
    fn no_column_can_be_dragged_away() {
        let columns = Columns([136, 0, 142, 78]);
        assert_eq!(columns.with_edge_moved(Column::Type, 500.0, 800.0), Columns([48, 0, 230, 78]));
        assert_eq!(columns.with_edge_moved(Column::Type, -500.0, 800.0), Columns([230, 0, 48, 78]));
        assert_eq!(columns.with_edge_moved(Column::Modified, 900.0, 500.0), Columns([170, 0, 142, 78]));
        // Too narrow to show Type, so it has no edge to move.
        assert_eq!(columns.with_edge_moved(Column::Type, 10.0, 400.0), columns);
    }

    #[test]
    fn saved_text_is_checked() {
        let columns = Columns([200, 0, 142, 78]);
        assert_eq!(Columns::parse(&columns.to_text()), Some(columns));
        for bad in ["", "1,2,3", "136,0,142,x", "136,0,142,5", "136,0,142,9999", "136,0,142,78,78"] {
            assert_eq!(Columns::parse(bad), None, "{bad}");
        }
    }
}
