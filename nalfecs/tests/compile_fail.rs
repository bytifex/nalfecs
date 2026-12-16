//! Code that must not compile: every file in `tests/ui/` must fail with the
//! error recorded next to it in its `.stderr` file. Among others:
//!
//! - component references and handles cannot outlive or alias their locks
//!   (`soundness_*`, `write_views_cannot_escape`), a change-tracked
//!   component cannot be written without recording the change (`split_*`),
//!   and written components cannot be separated from their objects
//!   (`components_cannot_*`),
//! - views only read (`views_only_read`), `update_later` closures are
//!   `Send + 'static` (`update_later_needs_*`), and bulk updates' closures
//!   `Fn` too (`update_all_later_needs_fn`),
//! - objects can only be added and removed by queuing, and internals are
//!   not reachable (`no_*`, `internals_are_not_public`),
//! - bad `#[nalfecs::object]` input is a compile error (`duplicate_*`,
//!   `invalid_container_name`, `object_with_lifetime`,
//!   `container_is_as_private_as_the_object`),
//! - a macro's component list must match its view's, and removal
//!   subscriptions only read (`view_list*`, `removed_objects_are_read_only`).
//!
//! The recorded errors depend on the compiler's wording, so CI runs this test
//! with one pinned Rust version. After changing it, or a message, regenerate
//! them with `TRYBUILD=overwrite cargo test --test compile_fail` and review
//! the diff.

#[test]
fn compile_fail() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}
