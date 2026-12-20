//! Incidents and on-call, as a chat client sees them.
//!
//! Every decision is taken here. A client follows the event feed, shows what
//! it reads, and offers the actions it receives. See
//! `docs/specs/discord-oncall-bot.md`.

pub mod actions;
pub mod events;
pub mod feed;
pub mod links;
pub mod paging;
pub mod schedule;
