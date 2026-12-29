//! Give each agent task its own copy of a project, merge the results, and land
//! them safely.
//!
//! ```no_run
//! use agent_changeset::{LandOptions, Landing, Merge, Store, StoreOptions};
//!
//! # fn main() -> agent_changeset::Result<()> {
//! let store = Store::open(StoreOptions::new("/path/to/project", "/path/to/app-data"))?;
//! let changeset = store.begin("task-42")?;
//! // ... let an agent work in `changeset.root()` ...
//! match changeset.merge()? {
//!     Merge::Clean(merged) => {
//!         // ... run checks in `changeset.root()`, which now holds the merged files ...
//!         match changeset.land(&merged, LandOptions::default())? {
//!             Landing::Landed(landed) => println!("{} files", landed.changes.len()),
//!             Landing::ProjectChanged(_) => { /* merge again */ }
//!             Landing::NeedsApproval(paths) => { /* ask a person */ }
//!         }
//!     }
//!     Merge::Conflicts(conflicts) => { /* resolve in `changeset.root()` */ }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! See `docs/design.md` in the repository for the guarantees and their limits.

mod error;
#[doc(hidden)]
pub mod failpoint;
mod history;
#[doc(hidden)]
pub mod json;
mod fsx;
mod git;
mod land;
mod links;
mod path;
mod private;
mod scan;
mod state;
mod store;
mod telemetry;

pub use error::{Error, Result};
pub use fsx::FileState;
pub use git::{Blob, BlobKind};
pub use history::{Action, Actor, FileChange, History, HistoryOptions, HistoryQuery, Record};
pub use land::{Changed, Direction, Recovery};
pub use path::Sensitive;
pub use scan::{Limits, SkipReason, Skipped};
pub use state::{Conflict, Status};
pub use store::{
    Capture, Change, ChangeKind, Changeset, ChangesetInfo, Content, Edit, Expected, LandOptions,
    Landed, Landing, Merge, Merged, Store, StoreOptions, Undo, Usage,
};
pub use telemetry::TelemetryOptions;
