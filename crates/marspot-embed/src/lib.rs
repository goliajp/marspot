//! Hosting agent sessions inside another process, without the marspot
//! app.  Nothing here yet: the crate exists so its dependency closure is
//! fixed and checked before the first line of it is written.

// the crates this library is built from, named so the closure is the
// one the dependency gate checks
use marspot_accounts as _;
use marspot_adapters as _;
use marspot_agent as _;
use marspot_json as _;
use marspot_linkify as _;
use marspot_peer as _;
use marspot_proc as _;
use marspot_sort as _;
use marspot_sys as _;
use marspot_term as _;
