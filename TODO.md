# Todo
* consider generating `Container` also
  * generate a field for each object container, instead of a list of `Box<dyn ObjectContainer>`
  * this may make the duplicate object type check of `Container::new` a compile error

* choose archetype or object

* be able to work on structs with unnamed fields

* consider writing a view's component list only once
  * the view type knows the components and how they are locked, but not
    `track mut`, `changed` and `added`, which the macros need
  * putting those in the type would let `container_iter!(&mut view)` work
    without a list, but makes `<changed A>` and `<A>` views different types

* views locked together that read the same component share one guard, cast
  on every access; casting once needs `unsafe`, or a recursive read lock
  (parking_lot 0.13 only has it as a lock type, which lets writers starve)
