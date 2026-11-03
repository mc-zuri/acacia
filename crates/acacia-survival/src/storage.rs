//! The storage room's chests: what they hold (as last seen), putting the bag's surplus away and taking
//! out what a plan needs.

use crate::ctx::Ctx;
use crate::knowledge::id;

/// How many of an item (or any of a `#tag`) the storage held when its chests were last opened.
pub fn stored(ctx: &Ctx, what: &str) -> u32 {
    match what.strip_prefix('#') {
        Some(tag) => {
            let tag = id(tag);
            stored_where(ctx, |n| crate::planner::of_tag(&tag, n))
        }
        None => {
            let name = id(what);
            stored_where(ctx, |n| n == name)
        }
    }
}

/// How many stored items a test takes.
pub fn stored_where(ctx: &Ctx, test: impl Fn(&str) -> bool) -> u32 {
    let Some(base) = &ctx.memory.base else { return 0 };
    base.chests.iter().flat_map(|c| c.contents.iter()).filter(|(n, _)| test(n)).map(|(_, c)| c).sum()
}
