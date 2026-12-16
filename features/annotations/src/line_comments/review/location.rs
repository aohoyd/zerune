//! The file viewer displays only working text. Historical selections remain
//! visible under the file, even when a line in the working copy looks identical.
use super::{Placement, Side};
pub use opencode_code_view::notes::location::Location;

pub fn in_file(placement: &Placement, text: &str, version: Option<&str>) -> Location {
    let Placement::Line { side: Side::New, start_line, end_line, excerpt, source_version, .. } = placement else {
        return Location::Unplaced("No working file selection");
    };
    let original = version.is_some() && version == source_version.as_deref();
    opencode_code_view::notes::location::locate(text, *start_line, *end_line, excerpt, original)
}
