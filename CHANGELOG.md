# Changelog

All notable changes to nalfecs are recorded here. The project follows
[semantic versioning](https://semver.org/); before 1.0, a breaking change
increases the minor version (0.1 to 0.2).

## [Unreleased]

The first release.

- Structure-of-arrays storage: `#[nalfecs::object]` stores each field of a
  struct in its own dense array, generic objects included.
- Views lock only the components they need, in a fixed order, so threads
  cannot deadlock each other; a thread that would deadlock itself panics.
  A view's component list is part of its type: `container_iter!`,
  `container_get!` and `object_container_iter!` must use the same list, or
  they do not compile.
- Objects are added and removed in deferred scopes (`Container::deferred`,
  `Container::deferred_async`), committed when the scope ends and applied as
  soon as their object type is free, without blocking.
- Optional components (`?A`), change detection for components marked
  `#[track_changes]` (`changed A`, `track mut A`, `added`), and removal
  events for read-only view descriptors (`subscribe_to_removals`,
  `removed_iter!`).
- Works in the browser (`wasm32-unknown-unknown`); needs Rust 1.95.
