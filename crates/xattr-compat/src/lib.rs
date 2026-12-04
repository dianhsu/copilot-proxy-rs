//! GPUI's zed-async-tar still requests xattr 0.2 and only uses `set`.
//! Delegate to the maintained implementation rather than pinning an old libc.
pub use xattr_current::set;
