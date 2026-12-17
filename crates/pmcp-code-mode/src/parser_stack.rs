//! A stack that a recursive parser cannot overflow.

/// Stack for each byte of source: one byte can open one nesting level, and an
/// unoptimized build spends up to this much on a level. The pages are only
/// committed when touched, and the caller limits the length of the source.
const STACK_PER_BYTE: usize = 16 * 1024;

/// Runs `f`, which parses `source`, on a stack sized for it. A deep syntax tree
/// must be dropped inside `f`: that recurses as well.
pub(crate) fn sized_for<T>(source: &str, f: impl FnOnce() -> T) -> T {
    let stack = 1024 * 1024 + source.len().saturating_mul(STACK_PER_BYTE);
    stacker::grow(stack, f)
}
