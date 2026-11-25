//! Audio Files folder watching, take file name parsing and BWF reading.

pub mod bwf;
pub mod name;
pub mod timecode;
pub mod watch;

pub use bwf::{BwfError, BwfInfo};
pub use name::{ParsedName, TakeName};
pub use timecode::{TcRate, Timecode};
pub use watch::{FileEvent, FolderWatcher, TakeFile};
