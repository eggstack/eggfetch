//! Experimental Node.js bindings for eggfetch via N-API.
//!
//! A deliberately narrow prototype, not a supported binding: requests execute
//! through the synchronous C ABI (`eggfetch-ffi`) inside `spawn_blocking`;
//! bodies are UTF-8 strings only; responses are buffered eagerly; errors are
//! unstructured strings; `index.d.ts` has no generated declarations. See
//! `docs/architecture/ffi-and-node.md` for the support contract and
//! intentionally unsupported capabilities.

//! Lint stance follows the workspace `lints` table (pedantic warnings);
//! keep crate-level blanket `allow`/`deny(clippy::...)` forms out so
//! `scripts/check_lint_suppressions.sh` stays authoritative.

mod client;
mod response;

pub use client::*;
pub use response::*;
