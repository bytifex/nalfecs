//! Code that must not compile: every file in `tests/ui/` must fail with the
//! error recorded next to it in its `.stderr` file. Among others:
//!
//! - component references cannot outlive or alias their locks
//!   (`soundness_*`),
//! - objects can only be added and removed in deferred scopes, and internals
//!   are not reachable (`no_*`, `deferred_handle_cannot_escape*`,
//!   `internals_are_not_public`),
//! - bad `#[nalfecs::object]` input is a compile error (`duplicate_*`,
//!   `invalid_container_name`, `object_with_lifetime`,
//!   `container_is_as_private_as_the_object`).
//!
//! The recorded errors depend on the compiler's wording, so CI runs this test
//! with one pinned Rust version. After changing it, or a message, regenerate
//! them with `TRYBUILD=overwrite cargo test --test compile_fail` and review
//! the diff.

#[test]
fn compile_fail() {
    trybuild::TestCases::new().compile_fail("tests/ui/*.rs");
}
